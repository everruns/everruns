//! Partition by unique parent work before admission. Two individually valid
//! large closures must not fail merely because group commit put them together.
use super::*;
use crate::state::Command;

impl Gate {
    pub(in crate::storage::custody) fn partition(
        &self,
        parts: Vec<Command>,
        budget: usize,
    ) -> anyhow::Result<Vec<Vec<Command>>> {
        self.identity()?;
        anyhow::ensure!(
            !parts.is_empty() && parts.len() <= 1024 && (1..=65_536).contains(&budget),
            "native group work exceeds bound"
        );
        let mut costs = std::collections::BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut work = 0;
        let mut current = Vec::new();
        let mut batches = Vec::new();
        for part in parts {
            let Command::Part { id, .. } = &part else {
                anyhow::bail!("native group requires prepared frames")
            };
            let id = *id;
            let cost = match costs.get(&id) {
                Some(cost) => *cost,
                None => {
                    let count:i64=self.db.query_row(
                        "SELECT (SELECT count(*) FROM dependencies WHERE intent=i.id) FROM intents i
                         WHERE id=?1 AND scope IS ?2 AND phase IN(0,1)
                         AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata)",
                        params![id.as_bytes(),self.scope.as_ref().map(|s|s.as_slice())],|r|r.get(0))?;
                    let count = usize::try_from(count)?;
                    anyhow::ensure!(count <= budget, "native parent exceeds referent budget");
                    costs.insert(id, count);
                    count
                }
            };
            if !seen.contains(&id) && work + cost > budget {
                batches.push(std::mem::take(&mut current));
                seen.clear();
                work = 0;
            }
            if seen.insert(id) {
                work += cost;
            }
            current.push(part);
        }
        if !current.is_empty() {
            batches.push(current);
        }
        Ok(batches)
    }
}

#[cfg(test)]
mod tests;
