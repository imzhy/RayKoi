//! Best-effort site label from the start of one outbound TCP segment.
//! Only the normalized host survives this call. Never buffer or reassemble payloads.
pub(super) fn hostname(data: &[u8]) -> Option<String> {
    match data.first()? {
        22 => client_hello(data),
        b'A'..=b'Z' => {
            // Check the request line before handing an arbitrary packet to the
            // HTTP proxy parser. Limit work even on large offloaded segments.
            let data = &data[..data.len().min(8192)];
            let line = data
                .split_inclusive(|&b| b == b'\n')
                .next()?
                .strip_suffix(b"\n")?;
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let mut words = line.split(|&b| b == b' ');
            let method = words.next()?;
            if method.len() > 32
                || !method.iter().all(|b| b.is_ascii_uppercase() || *b == b'-')
                || words.next()?.is_empty()
                || !matches!(words.next()?, b"HTTP/1.0" | b"HTTP/1.1")
                || words.next().is_some()
            {
                return None;
            }
            crate::monitor::http_host(data).filter(|name| !name.is_empty())
        }
        _ => None,
    }
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (head, tail) = data.split_at_checked(len)?;
    *data = tail;
    Some(head)
}

fn length(data: &mut &[u8]) -> Option<usize> {
    Some(u16::from_be_bytes(take(data, 2)?.try_into().ok()?) as usize)
}

// The cleartext TLS record may extend beyond this segment. Require complete
// fields up to and including server_name, never read into the next record.
fn client_hello(mut data: &[u8]) -> Option<String> {
    if !matches!(take(&mut data, 3)?, [22, 3, 1..=3]) {
        return None;
    }
    let record_len = length(&mut data)?;
    if record_len > 16384 {
        return None;
    }
    let mut record = &data[..data.len().min(record_len)];
    let header = take(&mut record, 4)?;
    if header[0] != 1 {
        return None;
    }
    let hello_len = u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
    let body = &record[..record.len().min(hello_len)];
    let mut hello = body;
    if !matches!(take(&mut hello, 2)?, [3, 1..=3]) {
        return None;
    }
    take(&mut hello, 32)?; // random
    let session_len = take(&mut hello, 1)?[0] as usize;
    if session_len > 32 {
        return None;
    }
    take(&mut hello, session_len)?;
    let ciphers = length(&mut hello)?;
    if ciphers < 2 || ciphers % 2 != 0 {
        return None;
    }
    take(&mut hello, ciphers)?;
    let compression = take(&mut hello, 1)?[0] as usize;
    if compression == 0 {
        return None;
    }
    take(&mut hello, compression)?;
    let extensions = length(&mut hello)?;
    if body.len() - hello.len() + extensions != hello_len {
        return None;
    }

    while !hello.is_empty() {
        let kind = length(&mut hello)?;
        let size = length(&mut hello)?;
        let mut ext = take(&mut hello, size)?;
        if kind != 0 {
            continue;
        }
        // RFC 6066 permits at most one entry per name type. Only host_name
        // is defined, and its wire representation is an ASCII DNS name.
        if length(&mut ext)? != ext.len()
            || take(&mut ext, 1)? != [0]
            || length(&mut ext)? != ext.len()
        {
            return None;
        }
        let domain = std::str::from_utf8(ext).ok()?;
        let domain = domain.strip_suffix('.').unwrap_or(domain);
        if domain.len() > 253
            || !domain.split('.').all(|label| {
                (1..=63).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return None;
        }
        return Some(domain.to_ascii_lowercase());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::hostname;

    fn hello(name: &[u8]) -> Vec<u8> {
        fn field(data: &[u8]) -> Vec<u8> {
            let mut value = (data.len() as u16).to_be_bytes().to_vec();
            value.extend_from_slice(data);
            value
        }
        let mut entry = vec![0];
        entry.extend(field(name));
        let mut extensions = vec![0, 10, 0, 4, 0, 2, 0, 29, 0, 0];
        extensions.extend(field(&field(&entry)));
        extensions.extend([0, 21, 0, 2, 0, 0]); // padding after the SNI
        let mut body = vec![3, 3];
        body.extend([0; 32]);
        body.extend([0, 0, 2, 0x13, 1, 1, 0]);
        body.extend(field(&extensions));
        let mut handshake = vec![1, 0];
        handshake.extend(field(&body));
        let mut record = vec![22, 3, 1];
        record.extend(field(&handshake));
        record
    }

    #[test]
    fn sni_is_available_before_the_last_extension_arrives() {
        let bytes = hello(b"CDN.Example.TEST");
        for cut in 0..=bytes.len() {
            let expected = (cut >= bytes.len() - 6).then_some("cdn.example.test");
            assert_eq!(hostname(&bytes[..cut]).as_deref(), expected, "cut {cut}");
        }
        let mut short_record = bytes.clone();
        short_record[4] -= 7;
        assert_eq!(hostname(&short_record), None);
        let mut short_hello = bytes;
        short_hello[8] -= 1;
        assert_eq!(hostname(&short_hello), None);
    }

    #[test]
    fn invalid_and_non_client_hello_data_are_ignored() {
        for bad in [
            "",
            "user@site.test",
            "site.test/path",
            "site.test\0",
            "a..b",
            "-bad.test",
        ] {
            assert_eq!(hostname(&hello(bad.as_bytes())), None);
        }
        let mut server = hello(b"site.test");
        server[5] = 2;
        assert_eq!(hostname(&server), None);
        assert_eq!(
            hostname(b"\x17\x03\x03GET / HTTP/1.1\r\nHost: site.test\r\n"),
            None
        );
    }

    #[test]
    fn cleartext_requires_an_http_request_and_a_complete_host() {
        let request = b"GET /?private=1 HTTP/1.1\r\nhOsT: Example.Test.:80\r\n";
        assert_eq!(hostname(request).as_deref(), Some("example.test"));
        assert_eq!(hostname(&request[..request.len() - 2]), None);
        assert_eq!(
            hostname(b"CONNECT [2001:db8::1]:443 HTTP/1.1\r\n").as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(
            hostname(b"POST / HTTP/1.1\r\n\r\nHost: body.test\r\n"),
            None
        );
        assert_eq!(hostname(b"HTTP/1.1 200 OK\r\nHost: server.test\r\n"), None);
    }
}
