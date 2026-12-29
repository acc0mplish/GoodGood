//! Session minimum and maximum readings per sensor, grouped by scope so a
//! changed device or a disabled sensor group starts over.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extremes {
    pub min: f64,
    pub max: f64,
}

#[derive(Default)]
pub struct SensorRanges {
    scopes: BTreeMap<String, BTreeMap<String, Extremes>>,
    signatures: BTreeMap<String, String>,
}

impl SensorRanges {
    /// Keeps a scope's readings while its identity is unchanged and clears
    /// them when it is first seen or its signature changes.
    pub fn sync(&mut self, scope: &str, signature: &str) {
        if self.signatures.get(scope).map(String::as_str) != Some(signature) {
            self.scopes.remove(scope);
            self.signatures
                .insert(scope.to_owned(), signature.to_owned());
        }
    }

    /// Drops a scope and forgets its identity.
    pub fn remove(&mut self, scope: &str) {
        self.scopes.remove(scope);
        self.signatures.remove(scope);
    }

    /// Drops scopes of one kind (`gpu`, `disk`) that are no longer present.
    pub fn prune_kind<'a>(&mut self, kind: &str, active: impl IntoIterator<Item = &'a str>) {
        let active: std::collections::BTreeSet<&str> = active.into_iter().collect();
        let prefix = format!("{kind}:");
        self.scopes
            .retain(|scope, _| !scope.starts_with(&prefix) || active.contains(scope.as_str()));
        self.signatures
            .retain(|scope, _| !scope.starts_with(&prefix) || active.contains(scope.as_str()));
    }

    /// Records a numeric reading; missing and non-finite values are skipped.
    pub fn observe(&mut self, scope: &str, key: &str, value: Option<f64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        self.scopes
            .entry(scope.to_owned())
            .or_default()
            .entry(key.to_owned())
            .and_modify(|extreme| {
                extreme.min = extreme.min.min(value);
                extreme.max = extreme.max.max(value);
            })
            .or_insert(Extremes {
                min: value,
                max: value,
            });
    }

    pub fn get(&self, scope: &str, key: &str) -> Option<Extremes> {
        self.scopes.get(scope)?.get(key).copied()
    }

    pub fn clear(&mut self) {
        self.scopes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::SensorRanges;

    #[test]
    fn tracks_minimum_and_maximum_while_ignoring_missing_and_invalid_readings() {
        let mut ranges = SensorRanges::default();
        ranges.sync("cpu", "model-1");
        ranges.observe("cpu", "temperature", Some(50.));
        ranges.observe("cpu", "temperature", None);
        ranges.observe("cpu", "temperature", Some(f64::NAN));
        ranges.observe("cpu", "temperature", Some(f64::INFINITY));
        ranges.observe("cpu", "temperature", Some(72.));
        ranges.observe("cpu", "temperature", Some(41.));
        let extreme = ranges.get("cpu", "temperature").unwrap();
        assert_eq!((extreme.min, extreme.max), (41., 72.));
    }

    #[test]
    fn a_changed_device_identity_or_disabled_scope_starts_over() {
        let mut ranges = SensorRanges::default();
        ranges.sync("cpu", "model-1");
        ranges.observe("cpu", "temperature", Some(50.));
        ranges.sync("cpu", "model-1");
        assert_eq!(ranges.get("cpu", "temperature").unwrap().min, 50.);
        ranges.sync("cpu", "model-2");
        assert!(ranges.get("cpu", "temperature").is_none());
        ranges.observe("cpu", "temperature", Some(60.));
        ranges.observe("cpu", "temperature", Some(55.));
        let extreme = ranges.get("cpu", "temperature").unwrap();
        assert_eq!((extreme.min, extreme.max), (55., 60.));
    }

    #[test]
    fn removed_devices_and_clearing_drop_their_readings() {
        let mut ranges = SensorRanges::default();
        ranges.sync("gpu:1", "a");
        ranges.sync("gpu:2", "b");
        ranges.sync("disk:0", "c");
        ranges.observe("gpu:1", "temperature", Some(60.));
        ranges.observe("gpu:2", "temperature", Some(55.));
        ranges.observe("disk:0", "temperature", Some(40.));
        ranges.prune_kind("gpu", ["gpu:2"]);
        assert!(ranges.get("gpu:1", "temperature").is_none());
        assert!(ranges.get("gpu:2", "temperature").is_some());
        assert!(ranges.get("disk:0", "temperature").is_some());
        ranges.remove("gpu:2");
        ranges.sync("gpu:2", "b");
        assert!(ranges.get("gpu:2", "temperature").is_none());
        ranges.clear();
        assert!(ranges.get("disk:0", "temperature").is_none());
    }
}
