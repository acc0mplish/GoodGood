//! Turning the window aimer's answer into the process row to reveal.

use super::*;

/// What the aimer's result means for the process list.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Resolved {
    Process(Value),
    Cancelled,
    Empty,
    Missing(u32),
}

/// Resolves the aimer result against the latest snapshot's processes. A
/// process is the same instance only when its PID and, when the aimer could
/// read it, its creation time both match.
pub(super) fn resolve(processes: &[Value], result: &Value) -> Resolved {
    if boolean(result, "cancelled") {
        return Resolved::Cancelled;
    }
    let target = &result["target"];
    if !target.is_object() {
        return if boolean(result, "empty") {
            Resolved::Empty
        } else {
            Resolved::Cancelled
        };
    }
    let Some(pid) = target["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0)
    else {
        return Resolved::Empty;
    };
    let created = target["createTime"].as_i64();
    let found = processes.iter().find(|process| {
        process["pid"].as_u64() == Some(u64::from(pid))
            && created.is_none_or(|created| {
                process["createTime"]
                    .as_i64()
                    .is_none_or(|seen| seen == created || seen <= 0)
            })
    });
    match found {
        Some(process) => Resolved::Process(process.clone()),
        None => Resolved::Missing(pid),
    }
}

#[cfg(test)]
mod tests {
    use super::{Resolved, resolve};
    use serde_json::json;

    #[test]
    fn a_chosen_window_selects_its_process_instance() {
        let processes = vec![
            json!({"pid":100,"createTime":1000,"name":"a.exe"}),
            json!({"pid":200,"createTime":2000,"name":"b.exe"}),
        ];
        let result = json!({
            "cancelled": false,
            "empty": false,
            "target": {"pid": 200, "createTime": 2000, "title": "B", "class": "X", "rect": [0,0,1,1]}
        });
        assert_eq!(
            resolve(&processes, &result),
            Resolved::Process(processes[1].clone())
        );
        // A reused PID with another creation time is not the same process.
        let reused = json!({
            "target": {"pid": 200, "createTime": 3000, "title": "C", "class": "X", "rect": [0,0,1,1]}
        });
        assert_eq!(resolve(&processes, &reused), Resolved::Missing(200));
        // Without a creation time the PID alone identifies a pending row.
        let pending =
            vec![json!({"pid": 200, "createTime": -1, "name": "b.exe", "countersPending": true})];
        let no_time =
            json!({"target": {"pid": 200, "title": "C", "class": "X", "rect": [0,0,1,1]}});
        assert_eq!(
            resolve(&pending, &no_time),
            Resolved::Process(pending[0].clone())
        );
        // A window of a process that exited since the sample.
        let gone = json!({"target": {"pid": 999, "createTime": 1, "title": "", "class": "", "rect": [0,0,1,1]}});
        assert_eq!(resolve(&processes, &gone), Resolved::Missing(999));
    }

    #[test]
    fn cancelled_and_empty_answers_are_told_apart() {
        let processes = Vec::new();
        assert_eq!(
            resolve(&processes, &json!({"cancelled": true, "empty": false})),
            Resolved::Cancelled
        );
        assert_eq!(
            resolve(&processes, &json!({"cancelled": false, "empty": true})),
            Resolved::Empty
        );
        assert_eq!(
            resolve(&processes, &json!({"cancelled": false, "empty": false})),
            Resolved::Cancelled
        );
    }
}
