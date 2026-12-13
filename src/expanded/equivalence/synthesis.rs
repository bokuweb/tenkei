use super::{Failure, Features, Harness, Path, fs, harness, kani, project};
use crate::expanded::scalar::Inputs;
use serde_json::{Value, json};

fn outcomes(log: &str, prefixes: &[String], width: usize) -> Result<Vec<Option<bool>>, Failure> {
    let count = prefixes.len();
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
            [Some(true), Some(false)] => Ok(Some(false)),
            [Some(false), Some(true)] => Ok(Some(true)),
            [Some(true), Some(true)] if prefixes[row].len() < width => Ok(None),
            [Some(true), Some(true)] => {
                Err(format!("both outcomes reachable for input row {row}").into())
            }
            [Some(false), Some(false)] => Err(format!("unreachable input row {row}").into()),
            _ => Err(format!("missing Kani cover result for input row {row}").into()),
        })
        .collect()
}

fn decision(prefixes: &[String], rows: &[bool], index: usize) -> String {
    if rows.iter().all(|value| *value == rows[0]) {
        return rows[0].to_string();
    }
    let middle = prefixes.partition_point(|bits| bits.as_bytes()[index] == b'0');
    let yes = decision(&prefixes[middle..], &rows[middle..], index + 1);
    let no = decision(&prefixes[..middle], &rows[..middle], index + 1);
    match (yes.as_str(), no.as_str()) {
        ("true", "false") => format!("arg{index}"),
        ("false", "true") => format!("!arg{index}"),
        _ if yes == no => yes,
        _ => format!("if arg{index} {{ {yes} }} else {{ {no} }}"),
    }
}

fn split(prefix: &str, bits: usize) -> Vec<String> {
    if bits == 0 {
        return vec![prefix.to_owned()];
    }
    (0..1usize << bits)
        .map(|value| format!("{prefix}{value:0bits$b}"))
        .collect()
}

fn refine(
    prefixes: &[String],
    results: &[Option<bool>],
    width: usize,
) -> Result<Vec<String>, Failure> {
    let mixed = results.iter().filter(|r| r.is_none()).count();
    let room = 128 - prefixes.len();
    if mixed > room {
        return Err("synthesis exceeded 128 prefixes, group inputs with --predicate".into());
    }
    let step = (1 + room / mixed).ilog2().min(3) as usize;
    Ok(prefixes
        .iter()
        .zip(results)
        .flat_map(|(prefix, result)| {
            let bits = if result.is_some() {
                0
            } else {
                step.min(width - prefix.len())
            };
            split(prefix, bits)
        })
        .collect())
}

fn query(base: &str, prefixes: &[String]) -> String {
    let mut source = base.to_owned();
    for (row, prefix) in prefixes.iter().enumerate() {
        let mut test = String::from("true");
        for (i, bit) in prefix.bytes().enumerate() {
            let negation = if bit == b'0' { "!" } else { "" };
            test.push_str(&format!(" & {negation}bit{i}"));
        }
        source.push_str(&format!("    let row{row} = {test};\n"));
        for (index, output) in [(2 * row, "!output"), (2 * row + 1, "output")] {
            source.push_str(&format!(
                "    kani::cover!(row{row} && {output}, \"tenkei-{index}\");\n"
            ));
        }
    }
    source.push_str("}\n");
    source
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
    let width = args.len();
    source.push_str(&format!("    let output = {observed};\n"));
    for (i, arg) in args.iter().enumerate() {
        source.push_str(&format!("    let bit{i}: bool = {arg};\n"));
    }
    let mut prefixes = split("", if width <= 7 { width } else { 3 });
    let (harness, rows) = loop {
        let harness = query(&source, &prefixes);
        fs::write(dir.join("src/lib.rs"), &harness)?;
        let log = crate::kani::cover(&mut kani(&dir), "infer")?;
        let results = outcomes(&log, &prefixes, width)?;
        if results.iter().all(Option::is_some) {
            break (harness, results.into_iter().flatten().collect::<Vec<_>>());
        }
        prefixes = refine(&prefixes, &results, width)?;
    };
    let name = crate::expanded::entry_path(function)
        .rsplit("::")
        .next()
        .unwrap();
    Ok((
        inputs.source(name, &decision(&prefixes, &rows, 0)),
        json!({
            "backend": "kani", "harness": harness, "inputs": args,
            "prefixes": prefixes, "outcomes": rows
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
        assert_eq!(
            outcomes(&format!("{yes}{no}"), &split("", 0), 0).unwrap(),
            [Some(true)]
        );
        for invalid in [
            yes.clone(),
            format!("{yes}{yes}"),
            format!("{no}{yes}{}", cover(2, "SATISFIED")),
            format!("{no}{}", cover(1, "UNDETERMINED")),
            format!("{yes}{}", cover(0, "SATISFIED")),
            format!("{no}{}", cover(1, "UNSATISFIABLE")),
        ] {
            assert!(outcomes(&invalid, &split("", 0), 0).is_err());
        }
    }

    #[test]
    fn refuse_partial_coverage_when_refinement_exhausts_the_budget() {
        let full = split("", 7);
        assert!(refine(&full, &[None; 128], 8).is_err());
        let mut results = vec![Some(false); 64];
        results[63] = None;
        let more = refine(&split("", 6), &results, 8).unwrap();
        assert_eq!(
            &more[63..],
            ["11111100", "11111101", "11111110", "11111111"]
        );
    }

    #[test]
    fn first_parameter_selects_the_high_bit() {
        assert_eq!(
            decision(&split("", 2), &[false, false, true, false], 0),
            "if arg0 { !arg1 } else { false }"
        );
        assert_eq!(
            decision(&split("", 2), &[false, true, false, true], 0),
            "arg1"
        );
        assert_eq!(decision(&split("", 0), &[true], 0), "true");
    }
}
