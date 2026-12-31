//! Host-grouped recent paths so laptop and workstation lists can share one git file.

use std::collections::BTreeMap;
use std::fs;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentEntry {
    pub host: String,
    pub path: String,
}

impl RecentEntry {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            host: current_hostname(),
            path: path.into(),
        }
    }

    pub fn is_current_host(&self) -> bool {
        self.host == current_hostname()
    }
}

pub fn current_hostname() -> String {
    fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "unknown".into())
}

/// Keep this machine's recents first, then every other host's entries unchanged.
pub fn group_by_host(entries: Vec<RecentEntry>) -> Vec<RecentEntry> {
    let host = current_hostname();
    let mut current = Vec::new();
    let mut others = Vec::new();
    for entry in entries {
        if entry.host == host {
            current.push(entry);
        } else {
            others.push(entry);
        }
    }
    others.sort_by(|a, b| a.host.cmp(&b.host));
    current.extend(others);
    current
}

fn host_map(entries: &[RecentEntry]) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let current = current_hostname();
    map.entry(current.clone()).or_default();
    for entry in entries {
        map.entry(entry.host.clone())
            .or_default()
            .push(entry.path.clone());
    }
    let mut ordered = BTreeMap::new();
    if let Some(paths) = map.remove(&current) {
        ordered.insert(current, paths);
    }
    ordered.extend(map);
    ordered
}

pub fn serialize_recent_files<S>(entries: &[RecentEntry], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    host_map(entries).serialize(serializer)
}

pub fn deserialize_recent_files<'de, D>(deserializer: D) -> Result<Vec<RecentEntry>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawEntry {
        Pair(String, String),
        Path(String),
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        HostMap(BTreeMap<String, Vec<String>>),
        List(Vec<RawEntry>),
    }

    match Raw::deserialize(deserializer)? {
        Raw::HostMap(map) => {
            let mut out = Vec::new();
            let current = current_hostname();
            if let Some(paths) = map.get(&current) {
                for path in paths {
                    out.push(RecentEntry {
                        host: current.clone(),
                        path: path.clone(),
                    });
                }
            }
            for (host, paths) in map {
                if host == current {
                    continue;
                }
                for path in paths {
                    out.push(RecentEntry {
                        host: host.clone(),
                        path,
                    });
                }
            }
            Ok(out)
        }
        Raw::List(list) => Ok(list
            .into_iter()
            .map(|entry| match entry {
                RawEntry::Pair(host, path) => RecentEntry { host, path },
                RawEntry::Path(path) => RecentEntry::new(path),
            })
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Serialize, Deserialize)]
    struct Wrap {
        #[serde(
            serialize_with = "serialize_recent_files",
            deserialize_with = "deserialize_recent_files"
        )]
        recent_files: Vec<RecentEntry>,
    }

    #[test]
    fn reads_host_map_and_old_pairs() {
        let host = current_hostname();
        let map = format!(
            "[recent_files]\n{host} = [\"/tmp/a\"]\nkhinds-workstation = [\"/tmp/b\"]\n"
        );
        let parsed: Wrap = toml::from_str(&map).unwrap();
        assert_eq!(parsed.recent_files[0].path, "/tmp/a");
        assert_eq!(parsed.recent_files[0].host, host);
        assert_eq!(parsed.recent_files[1].host, "khinds-workstation");

        let pairs = "recent_files = [[\"khinds-laptop\", \"/tmp/c\"]]\n";
        let parsed: Wrap = toml::from_str(pairs).unwrap();
        assert_eq!(parsed.recent_files[0].path, "/tmp/c");
    }

    #[test]
    fn writes_host_map() {
        let wrap = Wrap {
            recent_files: vec![RecentEntry::new("/tmp/a")],
        };
        let text = toml::to_string(&wrap).unwrap();
        assert!(text.contains("[recent_files]"));
        assert!(text.contains(&current_hostname()));
        assert!(!text.contains("[["));
    }
}
