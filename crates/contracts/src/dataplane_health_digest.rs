//! Fixed v1 health-population digests, independent of JSON map order and
//! future optional OrgHealth fields. Part boundaries are protocol, not tunable.

use super::OrgHealth;
use sha2::{Digest, Sha256};

pub const HEALTH_PART_ORGS: usize = 1024;

pub struct HealthOrgDigest {
    hash: Sha256,
    count: u64,
}
impl Default for HealthOrgDigest {
    fn default() -> Self {
        Self::new()
    }
}
impl HealthOrgDigest {
    pub fn new() -> Self {
        let mut hash = Sha256::new();
        hash.update(b"everruns.health.orgs.v1\0");
        Self { hash, count: 0 }
    }
    pub fn push(&mut self, org: &OrgHealth) {
        self.hash.update((org.org_id.len() as u64).to_le_bytes());
        self.hash.update(org.org_id.as_bytes());
        for value in [
            org.sessions,
            org.running_turns,
            org.queued,
            org.agents_working,
        ] {
            self.hash.update(value.to_le_bytes());
        }
        self.count += 1;
    }
    pub fn finish_bytes(mut self) -> [u8; 32] {
        self.hash.update(b"\0count\0");
        self.hash.update(self.count.to_le_bytes());
        self.hash.finalize().into()
    }
    pub fn finish(self) -> String {
        hex::encode(self.finish_bytes())
    }
}

pub struct HealthPartsDigest {
    hash: Sha256,
    count: u64,
}
impl Default for HealthPartsDigest {
    fn default() -> Self {
        Self::new()
    }
}
impl HealthPartsDigest {
    pub fn new() -> Self {
        let mut hash = Sha256::new();
        hash.update(b"everruns.health.parts.v1\0");
        Self { hash, count: 0 }
    }
    pub fn push(&mut self, part_index: u32, org_count: u64, digest: [u8; 32]) {
        self.hash.update(part_index.to_le_bytes());
        self.hash.update(org_count.to_le_bytes());
        self.hash.update(digest);
        self.count += org_count;
    }
    pub fn finish(mut self) -> String {
        self.hash.update(b"\0count\0");
        self.hash.update(self.count.to_le_bytes());
        hex::encode(self.hash.finalize())
    }
}

pub struct HealthPopulationDigest {
    parts: HealthPartsDigest,
    current: HealthOrgDigest,
    count: usize,
    index: u32,
}
impl Default for HealthPopulationDigest {
    fn default() -> Self {
        Self::new()
    }
}
impl HealthPopulationDigest {
    pub fn new() -> Self {
        Self {
            parts: HealthPartsDigest::new(),
            current: HealthOrgDigest::new(),
            count: 0,
            index: 0,
        }
    }
    fn flush(&mut self) {
        let digest = std::mem::take(&mut self.current).finish_bytes();
        self.parts.push(self.index, self.count as u64, digest);
        self.index += 1;
        self.count = 0;
    }
    pub fn push(&mut self, org: &OrgHealth) {
        self.current.push(org);
        self.count += 1;
        if self.count == HEALTH_PART_ORGS {
            self.flush();
        }
    }
    pub fn finish(mut self) -> String {
        if self.count > 0 {
            self.flush();
        }
        self.parts.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(index: u32) -> OrgHealth {
        OrgHealth {
            org_id: format!("org-{index}"),
            sessions: index,
            running_turns: 2,
            queued: 3,
            agents_working: 4,
        }
    }
    #[test]
    fn population_root_matches_bounded_parts_and_binds_order_counts_and_content() {
        let rows: Vec<_> = (0..2050).map(row).collect();
        let mut population = HealthPopulationDigest::new();
        for org in &rows {
            population.push(org);
        }
        let root = population.finish();
        let mut parts = HealthPartsDigest::new();
        for (index, chunk) in rows.chunks(HEALTH_PART_ORGS).enumerate() {
            let mut digest = HealthOrgDigest::new();
            for org in chunk {
                digest.push(org);
            }
            parts.push(index as u32, chunk.len() as u64, digest.finish_bytes());
        }
        assert_eq!(root, parts.finish());
        let mut altered = HealthPopulationDigest::new();
        for org in rows.iter().rev() {
            altered.push(org);
        }
        assert_ne!(root, altered.finish());
        let mut altered = HealthPopulationDigest::new();
        for mut org in rows {
            org.queued += 1;
            altered.push(&org);
        }
        assert_ne!(root, altered.finish());
    }
    #[test]
    fn empty_population_and_part_boundaries_are_unambiguous() {
        assert_eq!(
            HealthPopulationDigest::new().finish(),
            HealthPartsDigest::new().finish()
        );
        let mut a = HealthPopulationDigest::new();
        let mut b = HealthPopulationDigest::new();
        for index in 0..1024 {
            a.push(&row(index));
            b.push(&row(index));
        }
        b.push(&row(1024));
        assert_ne!(a.finish(), b.finish());
    }
    #[test]
    fn v1_binary_framing_has_fixed_utf8_and_count_vectors() {
        let rows = [
            OrgHealth {
                org_id: "org-a".into(),
                sessions: 1,
                running_turns: 2,
                queued: 3,
                agents_working: 4,
            },
            OrgHealth {
                org_id: "org-ñ".into(),
                sessions: 5,
                running_turns: 6,
                queued: 7,
                agents_working: 8,
            },
        ];
        let mut leaf = HealthOrgDigest::new();
        let mut population = HealthPopulationDigest::new();
        for org in &rows {
            leaf.push(org);
            population.push(org);
        }
        assert_eq!(
            leaf.finish(),
            "6c98ae34e7fd90596bb661ff5366b7ac8fe6be82bf3654e2c0695c99261607b2"
        );
        assert_eq!(
            population.finish(),
            "47bacee833010ea50cd3fd83210fd7dc935dc6128810446c6673df597a5a10ca"
        );
    }
}
