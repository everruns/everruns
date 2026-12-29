//! Actual local append boundary, not an after-the-fact receipt. Default WALs
//! do not enable it; complete activation/selection qualification is separate.
use super::catalog::Catalog;

#[derive(Clone)]
pub(crate) struct AppendCustody {
    catalog: Catalog,
    legacy_through: u64,
}
impl AppendCustody {
    pub(super) fn new(catalog: Catalog, legacy_through: u64) -> Self {
        Self {
            catalog,
            legacy_through,
        }
    }
    pub(crate) fn validate(&self, entries: &[crate::types::Entry]) -> std::io::Result<()> {
        self.catalog
            .gate()
            .and_then(|gate| gate.bind_entries(entries, self.legacy_through))
            .map_err(std::io::Error::other)
    }
}
