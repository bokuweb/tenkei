use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{authored::source_file, gap::RuntimeLaw, instrument};

#[derive(Default)]
pub(super) struct Selection {
    pub(super) files: BTreeMap<PathBuf, String>,
    pub(super) sites: Vec<Site>,
    pub(super) callee_ranges: BTreeMap<PathBuf, BTreeMap<(usize, usize), String>>,
}

impl Selection {
    fn render_file(
        &mut self,
        file: PathBuf,
        source: &str,
        sites: &[instrument::Selection],
    ) -> Result<(), Box<dyn Error>> {
        let rendered = instrument::rewrite_with_spans(source, sites)
            .map_err(|error| format!("instrument {}: {error}", file.display()))?;
        self.callee_ranges
            .insert(file.clone(), rendered.callee_ranges);
        self.files.insert(file, rendered.source);
        Ok(())
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Site {
    file: PathBuf,
    line: usize,
    column: usize,
    operator: &'static str,
    pub(super) site: String,
}

#[derive(Serialize)]
pub(super) struct Candidate {
    file: PathBuf,
    #[serde(flatten)]
    comparison: instrument::Candidate,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlannedSite {
    file: PathBuf,
    line: usize,
    column: usize,
    site: String,
}

fn read_source(checkout: &Path, file: &Path) -> Result<String, Box<dyn Error>> {
    let path = source_file(checkout, file)
        .map_err(|error| format!("resolve Rust source {}: {error}", file.display()))?;
    Ok(fs::read_to_string(path)
        .map_err(|error| format!("read Rust source {}: {error}", file.display()))?)
}

fn discover(file: &Path, source: &str) -> Result<Vec<instrument::Candidate>, Box<dyn Error>> {
    Ok(instrument::candidates(source)
        .map_err(|error| format!("find comparisons in {}: {error}", file.display()))?)
}

pub(super) fn inventory(
    checkout: &Path,
    sources: &BTreeSet<PathBuf>,
) -> Result<Vec<Candidate>, Box<dyn Error>> {
    let mut inventory = Vec::new();
    for file in sources {
        inventory.extend(
            discover(file, &read_source(checkout, file)?)?
                .into_iter()
                .map(|comparison| Candidate {
                    file: file.clone(),
                    comparison,
                }),
        );
    }
    Ok(inventory)
}

pub(super) struct OwnedSelection {
    pub(super) selection: Selection,
    pub(super) per_law: Vec<Vec<String>>,
}

pub(super) fn owned(
    checkout: &Path,
    compiled: &BTreeSet<PathBuf>,
    workspace_prefix: &Path,
    laws: &[&RuntimeLaw],
) -> Result<OwnedSelection, Box<dyn Error>> {
    let owned_files: BTreeMap<_, _> = laws
        .iter()
        .flat_map(|law| law.files())
        .map(|file| (Path::new(file), file))
        .collect();
    let mut selection = Selection::default();
    let mut per_law = vec![Vec::new(); laws.len()];
    for file in compiled {
        let Some(&relative) = file
            .strip_prefix(workspace_prefix)
            .ok()
            .and_then(|relative| owned_files.get(relative))
        else {
            continue;
        };
        let source = read_source(checkout, file)?;
        let mut plan = Vec::new();
        for candidate in discover(file, &source)? {
            let matching: Vec<_> = laws
                .iter()
                .enumerate()
                .filter(|(_, law)| {
                    law.owns(
                        relative,
                        &source,
                        candidate.line,
                        candidate.column,
                        candidate.operator.len(),
                    )
                })
                .map(|(index, _)| index)
                .collect();
            if matching.is_empty() {
                continue;
            }
            let site = format!("{}:{}:{}", file.display(), candidate.line, candidate.column);
            for index in matching {
                per_law[index].push(site.clone());
            }
            plan.push(instrument::Selection {
                line: candidate.line,
                column: candidate.column,
                site: site.clone(),
            });
            selection.sites.push(Site {
                file: file.clone(),
                line: candidate.line,
                column: candidate.column,
                operator: candidate.operator,
                site,
            });
        }
        if !plan.is_empty() {
            selection.render_file(file.clone(), &source, &plan)?;
        }
    }
    Ok(OwnedSelection { selection, per_law })
}

fn compiled_path(sources: &BTreeSet<PathBuf>, file: &Path) -> Result<PathBuf, Box<dyn Error>> {
    sources.get(file).cloned().ok_or_else(|| {
        format!(
            "source {} was not compiled for the selected Cargo target",
            file.display()
        )
        .into()
    })
}

pub(super) fn select(
    checkout: &Path,
    sources: &BTreeSet<PathBuf>,
    plan: Option<&Path>,
    automatic: &[PathBuf],
) -> Result<Selection, Box<dyn Error>> {
    let mut requests: BTreeMap<PathBuf, Option<Vec<instrument::Selection>>> = BTreeMap::new();
    let mut site_names = BTreeSet::new();
    if let Some(plan) = plan {
        if !automatic.is_empty() {
            return Err("select a plan or automatic sources".into());
        }
        let entries: Vec<PlannedSite> = serde_json::from_slice(&fs::read(plan)?)
            .map_err(|error| format!("read comparison plan {}: {error}", plan.display()))?;
        for PlannedSite {
            file,
            line,
            column,
            site,
        } in entries
        {
            let file = compiled_path(sources, &file)?;
            if !site_names.insert(site.clone()) {
                return Err(format!("duplicate comparison site {site:?}").into());
            }
            requests
                .entry(file)
                .or_default()
                .get_or_insert_default()
                .push(instrument::Selection { line, column, site });
        }
    } else {
        for file in automatic {
            let file = compiled_path(sources, file)?;
            if requests.insert(file.clone(), None).is_some() {
                return Err(format!("duplicate automatic source {}", file.display()).into());
            }
        }
    }

    let mut selection = Selection::default();
    for (file, explicit) in requests {
        let source = read_source(checkout, &file)?;
        let discovered: BTreeMap<_, _> = discover(&file, &source)?
            .into_iter()
            .map(|candidate| ((candidate.line, candidate.column), candidate.operator))
            .collect();
        let selected = if let Some(explicit) = explicit {
            explicit
        } else {
            let name = file
                .to_str()
                .ok_or("automatic comparison site path is not UTF-8")?;
            discovered
                .keys()
                .map(|&(line, column)| instrument::Selection {
                    line,
                    column,
                    site: format!("{name}:{line}:{column}"),
                })
                .collect()
        };
        if selected.is_empty() {
            continue;
        }
        selection.render_file(file.clone(), &source, &selected)?;
        selection
            .sites
            .extend(selected.into_iter().map(|selection| Site {
                file: file.clone(),
                line: selection.line,
                column: selection.column,
                operator: discovered[&(selection.line, selection.column)],
                site: selection.site,
            }));
    }
    if selection.sites.is_empty() {
        return Err("no supported comparisons selected".into());
    }
    Ok(selection)
}

pub(super) fn retaining(
    checkout: &Path,
    previous: &Selection,
    excluded: &BTreeSet<String>,
) -> Result<Option<Selection>, Box<dyn Error>> {
    let sites: Vec<_> = previous
        .sites
        .iter()
        .filter(|site| !excluded.contains(&site.site))
        .cloned()
        .collect();
    if sites.is_empty() {
        return Ok(None);
    }
    let mut plans: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for site in &sites {
        plans
            .entry(site.file.clone())
            .or_default()
            .push(instrument::Selection {
                line: site.line,
                column: site.column,
                site: site.site.clone(),
            });
    }
    let mut selection = Selection {
        sites,
        ..Selection::default()
    };
    for (file, plan) in plans {
        let source = read_source(checkout, &file)?;
        selection.render_file(file, &source, &plan)?;
    }
    Ok(Some(selection))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (tempfile::TempDir, BTreeSet<PathBuf>) {
        let directory = tempfile::tempdir().unwrap();
        let paths = BTreeSet::from([PathBuf::from("first.rs"), PathBuf::from("second.rs")]);
        fs::write(
            directory.path().join("first.rs"),
            "fn first(x: i32) -> bool { x < 3 }\n",
        )
        .unwrap();
        fs::write(
            directory.path().join("second.rs"),
            "fn second(x: i32) -> bool { x == 3 }\n",
        )
        .unwrap();
        (directory, paths)
    }

    #[test]
    fn automatic_sites_are_sorted_and_match_the_inventory() {
        let (directory, sources) = fixture();
        let checkout = directory.path();
        let rows = serde_json::to_value(inventory(checkout, &sources).unwrap()).unwrap();
        assert_eq!(
            rows,
            json!([
                { "file": "first.rs", "line": 1, "column": 30, "operator": "<" },
                { "file": "second.rs", "line": 1, "column": 31, "operator": "==" }
            ])
        );
        let selection = select(
            checkout,
            &sources,
            None,
            &[PathBuf::from("second.rs"), PathBuf::from("first.rs")],
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&selection.sites).unwrap(),
            json!([
                {
                    "file": "first.rs", "line": 1, "column": 30, "operator": "<",
                    "site": "first.rs:1:30"
                },
                {
                    "file": "second.rs", "line": 1, "column": 31, "operator": "==",
                    "site": "second.rs:1:31"
                }
            ])
        );
        assert!(
            selection.files[Path::new("first.rs")].contains("compare_scoped(\"first.rs:1:30\"")
        );
        assert_eq!(
            fs::read_to_string(checkout.join("first.rs")).unwrap(),
            "fn first(x: i32) -> bool { x < 3 }\n"
        );
    }

    #[test]
    fn retaining_rebuilds_ranges_without_changing_site_identity() {
        let (directory, sources) = fixture();
        let checkout = directory.path();
        let first = Path::new("first.rs");
        let source = "fn first(café: i32) -> bool { (café < 3) != (café == 5) }\n";
        fs::write(checkout.join(first), source).unwrap();
        let full = select(
            checkout,
            &sources,
            None,
            &[first.into(), PathBuf::from("second.rs")],
        )
        .unwrap();
        let survivor = full
            .sites
            .iter()
            .find(|site| site.file == first && site.operator == "==")
            .unwrap();
        let rejected = full
            .sites
            .iter()
            .filter(|site| site.site != survivor.site)
            .map(|site| site.site.clone())
            .collect();
        let retry = retaining(checkout, &full, &rejected).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&retry.sites).unwrap(),
            json!([survivor])
        );
        assert_eq!(retry.files.len(), 1);
        assert_eq!(retry.callee_ranges.len(), 1);
        let (&(start, end), site) = retry.callee_ranges[first].first_key_value().unwrap();
        assert_eq!(site, &survivor.site);
        assert_eq!(
            &retry.files[first][start..end],
            "::tenkei::mutation::compare_scoped"
        );
        let (&(previous_start, _), _) = full.callee_ranges[first]
            .iter()
            .find(|(_, site)| *site == &survivor.site)
            .unwrap();
        assert!(start < previous_start);
        assert!(retry.files[first].contains("café < 3) !="));
        assert_eq!(fs::read_to_string(checkout.join(first)).unwrap(), source);
        assert!(
            retaining(checkout, &retry, &BTreeSet::from([site.clone()]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn plans_reject_uncompiled_sources_missing_positions_and_duplicates() {
        let (directory, sources) = fixture();
        let checkout = directory.path();
        let plan = checkout.join("plan.json");
        let first = json!({"file":"first.rs","line":1,"column":30,"site":"compare"});
        let second = json!({"file":"second.rs","line":1,"column":31,"site":"different"});
        let select_plan = |entries| {
            fs::write(&plan, serde_json::to_vec(&entries).unwrap()).unwrap();
            select(checkout, &sources, Some(&plan), &[])
        };
        assert_eq!(
            select_plan(vec![first.clone(), second.clone()])
                .unwrap()
                .files
                .len(),
            2
        );
        for (key, value, message) in [
            ("file", json!("unused.rs"), "not compiled"),
            ("column", json!(60), "supported runtime comparison"),
            ("site", json!("compare"), "duplicate comparison site"),
        ] {
            let mut invalid = second.clone();
            invalid[key] = value;
            assert!(
                select_plan(vec![first.clone(), invalid])
                    .err()
                    .unwrap()
                    .to_string()
                    .contains(message)
            );
        }
        let mut duplicate = first.clone();
        duplicate["site"] = json!("another");
        assert!(
            select_plan(vec![first, duplicate])
                .err()
                .unwrap()
                .to_string()
                .contains("duplicate instrument position")
        );
    }

    #[test]
    fn inventory_names_an_unparseable_compiler_input() {
        let directory = tempfile::tempdir().unwrap();
        let fragment = PathBuf::from("fragment.rs");
        fs::write(directory.path().join(&fragment), "a < b").unwrap();
        let error = inventory(directory.path(), &BTreeSet::from([fragment]))
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("find comparisons in fragment.rs"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symbolic_links_even_in_compiler_sources() {
        let (directory, _) = fixture();
        let checkout = directory.path();
        let link = PathBuf::from("link.rs");
        std::os::unix::fs::symlink(checkout.join("first.rs"), checkout.join(&link)).unwrap();
        let error = select(checkout, &BTreeSet::from([link.clone()]), None, &[link])
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("must not traverse a symbolic link"));
    }
}
