use super::{Failure, Features, Harness, Path, fs, harness, kani, project};
use crate::expanded::scalar::Inputs;
use serde_json::{Value, json};

fn outcomes(log: &str, count: usize) -> Result<Vec<bool>, Failure> {
    let mut checks = vec![[None; 2]; count];
    let mut lines = log.lines();
    while let Some(line) = lines.next() {
        if !line.starts_with("Check ") || !line.contains(": infer.cover.") {
            continue;
        }
        let reached = match lines.next().map(str::trim) {
            Some("- Status: SATISFIED") => true,
            Some("- Status: UNSATISFIABLE") => false,
            _ => return Err("inconclusive Kani cover result".into()),
        };
        let index = lines
            .next()
            .and_then(|line| {
                line.trim()
                    .strip_prefix("- Description: \"tenkei-")?
                    .strip_suffix('"')?
                    .parse::<usize>()
                    .ok()
            })
            .ok_or("unexpected Kani cover label")?;
        if checks
            .get_mut(index / 2)
            .ok_or("invalid Kani cover index")?[index % 2]
            .replace(reached)
            .is_some()
        {
            return Err("duplicate Kani cover result".into());
        }
    }
    checks
        .into_iter()
        .enumerate()
        .map(|(row, pair)| match pair {
            [Some(true), Some(false)] => Ok(false),
            [Some(false), Some(true)] => Ok(true),
            [Some(true), Some(true)] => {
                Err(format!("both outcomes reachable for input row {row}").into())
            }
            [Some(false), Some(false)] => Err(format!("unreachable input row {row}").into()),
            _ => Err(format!("missing Kani cover result for input row {row}").into()),
        })
        .collect()
}

fn decision(rows: &[bool], index: usize) -> String {
    if rows.iter().all(|value| *value == rows[0]) {
        return rows[0].to_string();
    }
    let (low, high) = rows.split_at(rows.len() / 2);
    let yes = decision(high, index + 1);
    let no = decision(low, index + 1);
    match (yes.as_str(), no.as_str()) {
        ("true", "false") => format!("arg{index}"),
        ("false", "true") => format!("!arg{index}"),
        _ if yes == no => yes,
        _ => format!("if arg{index} {{ {yes} }} else {{ {no} }}"),
    }
}

pub(in crate::expanded) fn synthesize(
    root: &Path,
    manifest: &Path,
    features: &Features,
    function: &str,
    inputs: &Inputs,
) -> Result<(String, Value), Failure> {
    let dir = project(root, manifest, features, false)?;
    let Harness {
        mut source,
        observed,
        args,
    } = harness(function, inputs, "infer")?;
    source.push_str(&format!(
        "    let output = {observed};\n    let row = 0usize;\n"
    ));
    for arg in &args {
        source.push_str(&format!("    let row = (row << 1) | usize::from({arg});\n"));
    }
    let count = 1 << args.len();
    for i in 0..count * 2 {
        let row = i / 2;
        let predicate = if i % 2 == 0 { "!output" } else { "output" };
        source.push_str(&format!(
            "    kani::cover!(row == {row} && {predicate}, \"tenkei-{i}\");\n"
        ));
    }
    source.push_str("}\n");
    fs::write(dir.join("src/lib.rs"), &source)?;
    let log = crate::kani::cover(&mut kani(&dir), "infer")?;
    let rows = outcomes(&log, count)?;
    let name = crate::expanded::entry_path(function)
        .rsplit("::")
        .next()
        .unwrap();
    Ok((
        inputs.source(name, &decision(&rows, 0)),
        json!({
            "backend": "kani", "harness": source, "inputs": args, "outcomes": rows
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_one_reachable_result_per_row() {
        let cover = |index, status| {
            format!(
                "Check 4: infer.cover.1\n - Status: {status}\n - Description: \"tenkei-{index}\"\n"
            )
        };
        let no = cover(0, "UNSATISFIABLE");
        let yes = cover(1, "SATISFIED");
        assert_eq!(outcomes(&format!("{yes}{no}"), 1).unwrap(), [true]);
        for invalid in [
            yes.clone(),
            format!("{yes}{yes}"),
            format!("{no}{yes}{}", cover(2, "SATISFIED")),
            format!("{no}{}", cover(1, "UNDETERMINED")),
            format!("{yes}{}", cover(0, "SATISFIED")),
            format!("{no}{}", cover(1, "UNSATISFIABLE")),
        ] {
            assert!(outcomes(&invalid, 1).is_err());
        }
    }

    #[test]
    fn first_parameter_selects_the_high_bit() {
        assert_eq!(
            decision(&[false, false, true, false], 0),
            "if arg0 { !arg1 } else { false }"
        );
        assert_eq!(decision(&[false, true, false, true], 0), "arg1");
        assert_eq!(decision(&[true], 0), "true");
    }
}
