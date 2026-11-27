//! Choice of the microphone for the delay measurement. Pure logic, no PipeWire types.
//!
//! The measurement must not record the Bluetooth speaker's own microphone: that switches
//! the speaker to the call profile.

use std::collections::BTreeMap;

/// The `device.api` of Bluetooth devices.
const BLUETOOTH_API: &str = "bluez5";

/// The `node.name` prefix of this app's own nodes.
const OWN_PREFIX: &str = "beatsync-";

/// One source node as the registry shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNode {
    pub node_name: String,
    /// The node has a `device.id` (virtual sources have none).
    pub has_device: bool,
    /// `device.api` of the node's device; `None` when the node has no device or the
    /// device is unknown.
    pub device_api: Option<String>,
    pub priority_session: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicChoice {
    /// The `node.name` to capture.
    Use(String),
    /// No source that is not Bluetooth and not our own.
    NoUsableMicrophone,
}

/// The registry's source nodes, each with the `device.api` of its device. `device_apis`
/// holds the `device.api` of the Device globals by registry id; `source_nodes` holds each
/// source node with its `device.id`. A source whose device is not known keeps `None`.
pub fn join_sources(
    device_apis: &BTreeMap<u32, String>,
    source_nodes: &BTreeMap<u32, (SourceNode, Option<u32>)>,
) -> Vec<SourceNode> {
    source_nodes
        .values()
        .map(|(node, device_id)| SourceNode {
            device_api: device_id.and_then(|id| device_apis.get(&id).cloned()),
            ..node.clone()
        })
        .collect()
}

fn usable(source: &SourceNode) -> bool {
    // A device with an unknown type could be the Bluetooth speaker: skip it.
    let device_known = !source.has_device || source.device_api.is_some();
    device_known
        && source.device_api.as_deref() != Some(BLUETOOTH_API)
        && !source.node_name.starts_with(OWN_PREFIX)
}

/// The default source if it is usable; else the usable source with the highest
/// `priority.session` (none counts as lowest; ties by `node.name` ascending).
/// `default_source` is a `node.name`.
pub fn choose_microphone(default_source: Option<&str>, sources: &[SourceNode]) -> MicChoice {
    if let Some(default) = default_source
        && let Some(source) = sources.iter().find(|s| s.node_name == default)
        && usable(source)
    {
        return MicChoice::Use(source.node_name.clone());
    }
    sources
        .iter()
        .filter(|s| usable(s))
        .min_by(|a, b| {
            b.priority_session
                .cmp(&a.priority_session)
                .then_with(|| a.node_name.cmp(&b.node_name))
        })
        .map_or(MicChoice::NoUsableMicrophone, |s| {
            MicChoice::Use(s.node_name.clone())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, api: Option<&str>, priority: Option<i64>) -> SourceNode {
        SourceNode {
            node_name: name.to_string(),
            has_device: api.is_some(),
            device_api: api.map(str::to_string),
            priority_session: priority,
        }
    }

    fn use_node(name: &str) -> MicChoice {
        MicChoice::Use(name.to_string())
    }

    #[test]
    fn default_alsa_source_is_used() {
        let sources = [
            source("alsa_input.a", Some("alsa"), Some(100)),
            source("alsa_input.b", Some("alsa"), Some(2000)),
        ];
        assert_eq!(
            choose_microphone(Some("alsa_input.a"), &sources),
            use_node("alsa_input.a")
        );
    }

    #[test]
    fn bluetooth_default_falls_back_to_highest_priority_then_name() {
        let sources = [
            source("bluez_input.x", Some("bluez5"), Some(5000)),
            source("alsa_input.b", Some("alsa"), Some(2000)),
            source("alsa_input.a", Some("alsa"), Some(2000)),
            source("alsa_input.c", Some("alsa"), Some(100)),
            source("virtual", None, None),
        ];
        assert_eq!(
            choose_microphone(Some("bluez_input.x"), &sources),
            use_node("alsa_input.a")
        );
    }

    #[test]
    fn missing_priority_counts_as_lowest() {
        let sources = [source("a", None, None), source("b", Some("alsa"), Some(1))];
        assert_eq!(choose_microphone(None, &sources), use_node("b"));
    }

    #[test]
    fn only_bluetooth_or_no_sources_is_no_usable_microphone() {
        let sources = [source("bluez_input.x", Some("bluez5"), Some(1))];
        assert_eq!(
            choose_microphone(Some("bluez_input.x"), &sources),
            MicChoice::NoUsableMicrophone
        );
        assert_eq!(
            choose_microphone(Some("x"), &[]),
            MicChoice::NoUsableMicrophone
        );
    }

    #[test]
    fn default_missing_from_the_list_uses_the_fallback_rule() {
        let sources = [
            source("alsa_input.a", Some("alsa"), Some(1)),
            source("alsa_input.b", Some("alsa"), Some(2)),
        ];
        assert_eq!(
            choose_microphone(Some("gone"), &sources),
            use_node("alsa_input.b")
        );
    }

    #[test]
    fn own_nodes_are_never_chosen() {
        let sources = [
            source("beatsync-sink.monitor", None, Some(9999)),
            source("alsa_input.a", Some("alsa"), Some(1)),
        ];
        assert_eq!(
            choose_microphone(Some("beatsync-sink.monitor"), &sources),
            use_node("alsa_input.a")
        );
        let only_own = [source("beatsync-mic", None, Some(1))];
        assert_eq!(
            choose_microphone(None, &only_own),
            MicChoice::NoUsableMicrophone
        );
    }

    #[test]
    fn bluetooth_is_decided_by_device_api_only() {
        let sources = [
            source("alsa_input.x", Some("bluez5"), Some(9000)),
            source("bluez_input.looks_bluetooth", Some("alsa"), Some(1)),
        ];
        assert_eq!(
            choose_microphone(Some("alsa_input.x"), &sources),
            use_node("bluez_input.looks_bluetooth")
        );
    }

    #[test]
    fn the_registry_join_gives_each_source_its_device_api() {
        // The worker keeps the Device globals' `device.api` by id and the source nodes with
        // their `device.id`; the join decides which sources are Bluetooth.
        let node = |name: &str, device: Option<u32>, priority: i64| {
            let source = SourceNode {
                node_name: name.to_string(),
                has_device: device.is_some(),
                device_api: None,
                priority_session: Some(priority),
            };
            (source, device)
        };
        let device_apis = BTreeMap::from([(30, "bluez5".to_string()), (31, "alsa".to_string())]);
        let source_nodes = BTreeMap::from([
            (40, node("bluez_input.speaker", Some(30), 3000)),
            (41, node("alsa_input.usb", Some(31), 1000)),
            (42, node("alsa_input.unknown", Some(99), 2000)),
            (43, node("virtual", None, 500)),
        ]);
        let sources = join_sources(&device_apis, &source_nodes);
        let apis: Vec<_> = sources
            .iter()
            .map(|s| (s.node_name.as_str(), s.has_device, s.device_api.as_deref()))
            .collect();
        assert_eq!(
            apis,
            [
                ("bluez_input.speaker", true, Some("bluez5")),
                ("alsa_input.usb", true, Some("alsa")),
                ("alsa_input.unknown", true, None),
                ("virtual", false, None),
            ]
        );
        // The Bluetooth default and the source of an unknown device are skipped.
        assert_eq!(
            choose_microphone(Some("bluez_input.speaker"), &sources),
            use_node("alsa_input.usb")
        );
    }

    #[test]
    fn source_with_unknown_device_is_skipped() {
        let unknown = SourceNode {
            node_name: "alsa_input.unknown".to_string(),
            has_device: true,
            device_api: None,
            priority_session: Some(9000),
        };
        let known = source("alsa_input.known", Some("alsa"), Some(1));
        let sources = [unknown.clone(), known];
        assert_eq!(
            choose_microphone(Some("alsa_input.unknown"), &sources),
            use_node("alsa_input.known")
        );
        assert_eq!(
            choose_microphone(None, &[unknown]),
            MicChoice::NoUsableMicrophone
        );
    }
}
