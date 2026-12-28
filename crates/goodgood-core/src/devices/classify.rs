// Ported from Plugged (https://github.com/TriptoAfsin/plugged), commit ff614fd.
// Copyright (C) 2026 Plugged contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// Original: crates/plugged-windows/src/windows/mod.rs (first_interface_is_mouse,
// classify, and the gaming_mouse_with_keyboard_interfaces test).
// Modified on 2026-12-28 for GoodGood: adapted to our device records and pure
// functions; Windows queries live in devices/mod.rs.

use super::{DeviceBus, DeviceKind};

/// One devnode as the pure classifier sees it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct KindNode<'a> {
    pub class: &'a str,
    pub instance_id: &'a str,
    pub enumerator: &'a str,
    pub problem: Option<u32>,
}

impl<'a> KindNode<'a> {
    fn class_is(&self, class: &str) -> bool {
        self.class.eq_ignore_ascii_case(class)
    }
}

/// Whether a USB device's first interface is a mouse and not a keyboard.
/// Gaming mice add keyboard interfaces for their macro buttons, often more
/// than one, so counting alone calls them keyboards.
fn first_interface_is_mouse(nodes: &[KindNode<'_>]) -> bool {
    let first = |class: &str| {
        nodes
            .iter()
            .any(|node| node.class_is(class) && node.instance_id.to_uppercase().contains("&MI_00"))
    };
    first("Mouse") && !first("Keyboard")
}

/// Whether a lowercase device name mentions `needle`. A short word has to stand
/// alone, give or take a plural or a model number: "mic" is not in "Microsoft",
/// nor "pen" in "OpenRGB".
fn mentions(name: &str, needle: &str) -> bool {
    if needle.len() > 5 {
        return name.contains(needle);
    }
    name.split(|character: char| !character.is_alphanumeric())
        .map(|word| word.trim_end_matches(|character: char| character.is_ascii_digit()))
        .any(|word| word == needle || word.strip_suffix('s') == Some(needle))
}

/// What a group of devnodes (one physical device) is.
pub(crate) fn classify(nodes: &[KindNode<'_>], name: &str) -> DeviceKind {
    let has = |class: &str| nodes.iter().any(|node| node.class_is(class));
    let lower = name.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| mentions(&lower, word));
    if has("DiskDrive") || has("CDROM") {
        return DeviceKind::Storage;
    }
    if has("Camera") || has("Image") {
        return DeviceKind::Camera;
    }
    if has("Monitor") {
        return DeviceKind::Monitor;
    }
    if nodes
        .iter()
        .any(|node| node.class_is("Display") && node.enumerator == "PCI")
    {
        return DeviceKind::Graphics;
    }
    if has("XnaComposite")
        || has("XboxComposite")
        || says(&[
            "controller",
            "gamepad",
            "dualsense",
            "dualshock",
            "joystick",
        ]) && has("HIDClass")
    {
        return DeviceKind::Gamepad;
    }
    let count = |class: &str| nodes.iter().filter(|node| node.class_is(class)).count();
    let (mice, keyboards) = (count("Mouse"), count("Keyboard"));
    if mice + keyboards > 0 {
        return if says(&["receiver", "dongle", "unifying", "lightspeed", "bolt"]) {
            DeviceKind::Receiver
        } else if says(&["keyboard", "keeb"]) {
            DeviceKind::Keyboard
        } else if says(&["mouse", "mice", "trackball"]) {
            DeviceKind::Mouse
        } else if keyboards > mice && !first_interface_is_mouse(nodes) {
            DeviceKind::Keyboard
        } else if mice != keyboards {
            DeviceKind::Mouse
        } else {
            DeviceKind::Receiver
        };
    }
    if has("AudioEndpoint") || has("MEDIA") || has("AudioEndpointControl") {
        if says(&["bud", "airpod", "earphone", "earbud"]) {
            return DeviceKind::Earbuds;
        }
        if says(&["headset", "headphone"]) {
            return DeviceKind::Headphones;
        }
        // Render endpoints are flow 0, capture flow 1 ({0.0.1.…}).
        let render = nodes
            .iter()
            .any(|node| node.class_is("AudioEndpoint") && node.instance_id.contains("{0.0.0."));
        let capture = nodes
            .iter()
            .any(|node| node.class_is("AudioEndpoint") && node.instance_id.contains("{0.0.1."));
        if says(&["mic", "microphone"]) || capture && !render {
            return DeviceKind::Microphone;
        }
        return DeviceKind::Speaker;
    }
    if has("WPD") || says(&["phone", "iphone"]) {
        return DeviceKind::Phone;
    }
    if has("Printer") || has("PrintQueue") || nodes.iter().any(|node| node.enumerator == "USBPRINT")
    {
        return DeviceKind::Printer;
    }
    if nodes
        .iter()
        .any(|node| node.class_is("Bluetooth") && matches!(node.enumerator, "USB" | "PCI"))
    {
        return DeviceKind::BluetoothRadio;
    }
    if has("Net") {
        return DeviceKind::Network;
    }
    if says(&["pen", "stylus", "wacom"]) {
        return DeviceKind::Pen;
    }
    if nodes.iter().all(|node| node.class_is("USB")) && says(&["hub"]) {
        return DeviceKind::Hub;
    }
    if nodes.iter().any(|node| node.problem == Some(28)) {
        return DeviceKind::Unknown;
    }
    DeviceKind::Other
}

/// Bus a devnode hangs from, from its enumerator and kind.
pub(crate) fn bus_for(enumerator: &str, kind: DeviceKind) -> DeviceBus {
    let enumerator = enumerator.to_ascii_uppercase();
    if enumerator == "USB" {
        DeviceBus::Usb
    } else if enumerator == "PCI" {
        DeviceBus::Pcie
    } else if enumerator.starts_with("BTH") {
        DeviceBus::Bluetooth
    } else if kind == DeviceKind::Monitor {
        DeviceBus::Display
    } else if kind == DeviceKind::Storage {
        DeviceBus::Storage
    } else if kind == DeviceKind::Network {
        DeviceBus::Network
    } else if enumerator == "HDAUDIO" {
        DeviceBus::Audio
    } else {
        DeviceBus::Other
    }
}

/// Whether an enumerator names a software-only device Windows creates itself.
pub(crate) fn is_software_enumerator(enumerator: &str) -> bool {
    matches!(
        enumerator.to_ascii_uppercase().as_str(),
        "SWD" | "ROOT" | "HTREE" | "SW"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str, nodes: &[(&str, &str)]) -> DeviceKind {
        let nodes: Vec<KindNode> = nodes
            .iter()
            .map(|(class, id)| KindNode {
                class,
                instance_id: id,
                enumerator: "HID",
                problem: None,
            })
            .collect();
        classify(&nodes, name)
    }

    /// Device trees from a real machine.
    #[test]
    fn gaming_mouse_with_keyboard_interfaces() {
        let mouse = [
            ("Mouse", r"HID\VID_1532&PID_006E&MI_00\8&0&0&0000"),
            ("Keyboard", r"HID\VID_1532&PID_006E&MI_01&COL01\8&0&0&0000"),
            ("Keyboard", r"HID\VID_1532&PID_006E&MI_02\8&0&0&0000"),
        ];
        assert_eq!(
            kind("Razer DeathAdder Essential", &mouse),
            DeviceKind::Mouse
        );
        let keyboard = [
            ("Keyboard", r"HID\VID_0C45&PID_800A&MI_00\8&0&0&0000"),
            ("Keyboard", r"HID\VID_0C45&PID_800A&MI_01&COL03\8&0&0&0002"),
            ("Mouse", r"HID\VID_0C45&PID_800A&MI_01&COL04\8&0&0&0003"),
        ];
        assert_eq!(kind("AULA F108Pro", &keyboard), DeviceKind::Keyboard);
        // One of each stays a receiver.
        assert_eq!(kind("USB Device", &keyboard[1..]), DeviceKind::Receiver);
    }

    #[test]
    fn short_words_in_a_name_have_to_stand_alone() {
        let audio = [("AudioEndpoint", r"SWD\MMDEVAPI\{0.0.0.00000000}.{1}")];
        assert_eq!(kind("Microsoft Audio", &audio), DeviceKind::Speaker);
        assert_eq!(kind("Desk Mic", &audio), DeviceKind::Microphone);
        assert_eq!(kind("Galaxy Buds2 Pro", &audio), DeviceKind::Earbuds);
        let other = [("HIDClass", r"HID\VID_1234&PID_5678\1")];
        assert_eq!(kind("OpenRGB Device", &other), DeviceKind::Other);
        assert_eq!(kind("Pen Tablet", &other), DeviceKind::Pen);
        assert_eq!(kind("Contoso iPhone", &other), DeviceKind::Phone);
    }

    #[test]
    fn kinds_map_to_the_page_categories() {
        assert_eq!(
            DeviceKind::Processor.category(),
            super::super::DeviceCategory::System
        );
        assert_eq!(
            DeviceKind::Memory.category(),
            super::super::DeviceCategory::Memory
        );
        assert_eq!(
            DeviceKind::Storage.category(),
            super::super::DeviceCategory::Storage
        );
        assert_eq!(
            DeviceKind::Monitor.category(),
            super::super::DeviceCategory::Graphics
        );
        assert_eq!(
            DeviceKind::Hub.category(),
            super::super::DeviceCategory::Usb
        );
        assert_eq!(
            DeviceKind::Network.category(),
            super::super::DeviceCategory::Network
        );
        assert_eq!(
            DeviceKind::Speaker.category(),
            super::super::DeviceCategory::Audio
        );
        assert_eq!(
            DeviceKind::Mouse.category(),
            super::super::DeviceCategory::Input
        );
        assert_eq!(
            DeviceKind::BluetoothRadio.category(),
            super::super::DeviceCategory::Bluetooth
        );
        assert_eq!(
            DeviceKind::Unknown.category(),
            super::super::DeviceCategory::Other
        );
    }

    #[test]
    fn buses_and_software_devices_follow_their_enumerators() {
        assert_eq!(bus_for("USB", DeviceKind::Other), DeviceBus::Usb);
        assert_eq!(bus_for("BTHENUM", DeviceKind::Other), DeviceBus::Bluetooth);
        assert_eq!(bus_for("PCI", DeviceKind::Graphics), DeviceBus::Pcie);
        assert_eq!(bus_for("PCI", DeviceKind::Network), DeviceBus::Pcie);
        assert_eq!(bus_for("SCSI", DeviceKind::Storage), DeviceBus::Storage);
        assert_eq!(bus_for("HDAUDIO", DeviceKind::Other), DeviceBus::Audio);
        assert_eq!(bus_for("ACPI", DeviceKind::Other), DeviceBus::Other);
        assert!(is_software_enumerator("SWD"));
        assert!(is_software_enumerator("root"));
        assert!(!is_software_enumerator("USB"));
    }
}
