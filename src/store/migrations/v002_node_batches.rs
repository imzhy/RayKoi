//! V2 records an optional batch ID for multi-node imports. V1 manual nodes
//! remain independent. Register the version for clients that reject the new
//! field without rewriting profiles or guessing past import boundaries.
use super::Documents;
use anyhow::Result;

pub(super) fn apply(_files: &mut Documents) -> Result<()> {
    Ok(())
}
