use serde_json::json;
use tenkei::verification::serial::SerialHistory;

#[test]
fn scans_before_between_and_after_two_writes() {
    let intervals = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let interval = |(start, end)| json!({"start":start,"end":end});
    for a in intervals {
        for b in intervals {
            for scan in intervals {
                for (rows, order, times) in [
                    (json!([]), ["scan", "a", "b"], [scan, a, b]),
                    (json!([["k", 1]]), ["a", "scan", "b"], [a, scan, b]),
                    (json!([["k", 2]]), ["a", "b", "scan"], [a, b, scan]),
                ] {
                    let input = json!({
                        "initial":{"k":null}, "final":{"k":2},
                        "transactions":[
                            {"id":"b","interval":interval(b),"reads":{},"writes":{"k":2}},
                            {"id":"a","interval":interval(a),"reads":{},"writes":{"k":1}},
                            {"id":"scan","interval":interval(scan),"reads":{},"writes":{},
                             "ranges":[{"start":"k","end":"l","rows":rows}]}
                        ]
                    });
                    let history: SerialHistory = serde_json::from_value(input).unwrap();
                    let report = history.audit().unwrap();
                    let [first, second, last] = times;
                    let possible = first.0 <= second.1 && first.0.max(second.0) <= last.1;
                    assert_eq!(report.serializable, possible, "{times:?} {order:?}");
                    assert_eq!(report.order, possible.then(|| order.to_vec()), "{times:?}");
                }
            }
        }
    }
}
