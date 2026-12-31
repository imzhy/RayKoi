use super::*;

fn tcp(out: bool, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![0; 40];
    p[0] = 0x45;
    p[2..4].copy_from_slice(&((40 + payload.len()) as u16).to_be_bytes());
    p[9] = 6;
    let local = [198, 18, 0, 1];
    let remote = [192, 0, 2, 7];
    p[12..16].copy_from_slice(if out { &local } else { &remote });
    p[16..20].copy_from_slice(if out { &remote } else { &local });
    p[20..24].copy_from_slice(if out {
        &[0xc4, 0x81, 0, 80]
    } else {
        &[0, 80, 0xc4, 0x81]
    });
    p[32] = 0x50;
    p[33] = flags;
    p.extend_from_slice(payload);
    p
}

fn route(routes: &Routes, bytes: &[u8], proxy: bool) {
    let key = parse(bytes).unwrap().key;
    routes.set_tun(key.local, key.remote, key.udp, proxy);
}

#[test]
fn meter_tracks_both_directions_and_reuse_without_storing_request_data() {
    let routes = Routes::default();
    let meter = Meter {
        sink: Sink::new(routes.clone()),
    };
    let request = tcp(
        true,
        0x18,
        b"GET /private?q=secret HTTP/1.1\r\nHost: site.test:80\r\n\r\n",
    );
    let reply = tcp(false, 0x18, b"HTTP/1.1 200 OK\r\n\r\n");
    meter.sink.packet(&tcp(true, 2, &[]));
    meter.sink.packet(&request);
    meter.sink.packet(&reply);
    let waiting = meter.sample();
    assert_eq!((waiting.up, waiting.down), (0, 0));
    assert!(waiting.usage.sites.is_empty());
    route(&routes, &request, true);
    let sample = meter.sample();
    let expected = (40 + request.len() as u64, reply.len() as u64);
    assert_eq!((sample.up, sample.down), expected);
    assert_eq!(sample.usage.sites["site.test"], expected);
    assert!(!serde_json::to_string(&sample).unwrap().contains("private"));
    assert!(meter.sample().usage.sites.is_empty());
    meter.sink.packet(&tcp(false, 1, &[]));
    meter.sink.packet(&tcp(true, 2, &[]));
    let sample = meter.sample();
    // Only the previous connection's FIN belongs to the proxy.
    assert_eq!(sample.usage.sites.len(), 1);
    assert_eq!(sample.usage.sites["site.test"], (0, 40));
    route(&routes, &request, false);
    meter.sink.packet(&request);
    meter.sink.packet(&reply);
    let direct = meter.sample();
    assert!(direct.usage.sites.is_empty() && direct.usage.apps.is_empty());
    assert_eq!((direct.up, direct.down), (expected.0, expected.1 + 40));
}

#[test]
fn mixed_routes_on_one_port_never_fill_gaps_with_direct_or_unknown_bytes() {
    let routes = Routes::default();
    let meter = Meter {
        sink: Sink::new(routes.clone()),
    };
    let proxy = tcp(true, 0x18, b"GET / HTTP/1.1\r\nHost: proxy.test\r\n\r\n");
    let mut direct = tcp(true, 0x18, b"GET / HTTP/1.1\r\nHost: direct.test\r\n\r\n");
    direct[19] = 8;
    let mut unknown = tcp(true, 0x18, b"GET / HTTP/1.1\r\nHost: unknown.test\r\n\r\n");
    unknown[19] = 9;
    route(&routes, &proxy, true);
    route(&routes, &direct, false);
    meter.sink.packet(&direct);
    meter.sink.packet(&proxy);
    meter.sink.packet(&unknown);
    let sample = meter.sample();
    assert_eq!((sample.up, sample.down), (proxy.len() as u64, 0));
    assert_eq!(sample.usage.sites.len(), 1);
    assert_eq!(sample.usage.sites["proxy.test"], (sample.up, sample.down));
    assert_eq!(
        sample.usage.apps.values().map(|v| v.0).sum::<u64>(),
        sample.up
    );
    meter.sink.packet(&direct);
    let next = meter.sample();
    assert_eq!(next.up, sample.up);
    assert!(next.usage.apps.is_empty());
}

#[test]
fn unconfirmed_traffic_expires_and_direct_bytes_never_leak_across_a_route_change() {
    let mut ledger = Ledger::default();
    let resolver = Resolver::default();
    let now = Instant::now();
    let data = tcp(true, 0x18, b"test");
    ledger.observe(parse(&data).unwrap(), now, &resolver);
    let later = now + ROUTE_WAIT;
    assert_eq!(ledger.sample(later).up, 0);
    assert!(ledger.flows.is_empty());
    route(&ledger.routes, &data, false);
    ledger.observe(parse(&data).unwrap(), later, &resolver);
    assert_eq!(ledger.sample(later).up, 0);
    ledger.observe(parse(&data).unwrap(), later, &resolver);
    route(&ledger.routes, &data, true);
    assert_eq!(ledger.sample(later).up, 0);
    ledger.observe(parse(&data).unwrap(), later, &resolver);
    assert_eq!(ledger.sample(later).up, data.len() as u64);
}

#[test]
fn translated_gateway_leg_is_not_counted_as_another_application_or_site() {
    let routes = Routes::default();
    let meter = Meter {
        sink: Sink::new(routes.clone()),
    };
    let mut forward = tcp(true, 0x10, &[]);
    forward[16..20].copy_from_slice(&[198, 18, 0, 2]);
    let mut reverse = tcp(false, 0x10, &[]);
    reverse[12..16].copy_from_slice(&[198, 18, 0, 2]);
    route(&routes, &forward, true);
    route(&routes, &tcp(true, 0x10, &[]), true);
    meter.sink.packet(&forward);
    meter.sink.packet(&reverse);
    meter.sink.packet(&tcp(true, 0x10, &[]));
    let reply = meter.sample();
    assert_eq!((reply.up, reply.down), (40, 0));
    assert_eq!(reply.usage.sites.len(), 1);
    assert_eq!(reply.usage.sites["192.0.2.7"], (40, 0));
    meter.sink.packet(&reverse);
    assert_eq!(meter.sample().down, 0);
}

#[test]
fn v6_udp_extension_headers_and_idle_expiry() {
    let mut p = vec![0; 56];
    p[0] = 0x60;
    p[5] = 16;
    p[6] = 60;
    p[8..24].copy_from_slice(&Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 3).octets());
    let IpAddr::V6(local) = V6 else {
        unreachable!()
    };
    p[24..40].copy_from_slice(&local.octets());
    p[40] = 17;
    p[48..54].copy_from_slice(&[1, 187, 0xc4, 0x81, 0, 8]);
    let packet = parse(&p).unwrap();
    assert!(packet.key.udp);
    assert!(!packet.sent);
    assert_eq!(packet.key.remote.port(), 443);
    let mut ledger = Ledger::default();
    let now = Instant::now();
    let resolver = Resolver::default();
    let key = packet.key;
    ledger.routes.set_tun(key.local, key.remote, false, true);
    ledger.observe(packet, now, &resolver);
    assert_eq!(ledger.sample(now).down, 0);
    route(&ledger.routes, &p, true);
    let sample = ledger.sample(now);
    assert_eq!(sample.down, 56);
    assert_eq!(sample.usage.sites["2001:db8::3"], (0, 56));
    assert_eq!(ledger.flows.len(), 1);
    let later = now + UDP_IDLE;
    ledger.sample(later);
    assert!(ledger.flows.is_empty());
    ledger.observe(parse(&p).unwrap(), later, &resolver);
    route(&ledger.routes, &p, false);
    assert_eq!(ledger.sample(later).down, 56);
    p[6] = 44;
    p[43] = 8;
    assert!(parse(&p).is_none());
}

#[test]
fn rejects_foreign_endpoints_noninitial_fragments_and_short_headers() {
    let mut p = tcp(true, 0x10, &[]);
    for n in 0..40 {
        assert!(parse(&p[..n]).is_none());
    }
    p[7] = 1;
    assert!(parse(&p).is_none());
    p[7] = 0;
    p[12] = 10;
    assert!(parse(&p).is_none());
    p[12] = 198;
    p[32] = 0x30;
    assert!(parse(&p).is_none());
    p[32] = 0x50;
    p[2..4].copy_from_slice(&4096u16.to_be_bytes());
    assert_eq!(parse(&p).unwrap().len, 4096);
}
