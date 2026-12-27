//! Device parent/child structure (HW-10).
//!
//! The tree refers to devices only by their position in the input list and
//! never copies names or instance IDs. Parents that are missing, self-referring
//! or part of a cycle are placed safely, every device appears exactly once, and
//! depth is capped. Hiding software devices lifts their visible descendants to
//! the nearest visible ancestor. Siblings stay in input order.

use std::collections::HashMap;

use super::Device;

/// Deepest displayed level; deeper devices stay at this depth.
pub const MAX_DEPTH: usize = 32;

/// One device in pre-order display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    /// Position in the input device list.
    pub device: usize,
    /// Position of the parent in [`DeviceTree::nodes`], or `None` at the top.
    pub parent: Option<usize>,
    /// Distance from the top level, bounded by [`MAX_DEPTH`].
    pub depth: usize,
    /// Positions of the children in [`DeviceTree::nodes`], in display order.
    pub children: Vec<usize>,
}

/// A forest of devices in depth-first display order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceTree {
    pub nodes: Vec<TreeNode>,
}

/// Builds the display tree from the input list. Devices for which `hidden` is
/// true are omitted and their visible children are moved to the nearest visible
/// ancestor.
pub fn build(devices: &[&Device], hidden: impl Fn(usize) -> bool) -> DeviceTree {
    let count = devices.len();
    if count == 0 {
        return DeviceTree::default();
    }

    // The first device wins when an instance ID is somehow repeated.
    let mut by_id: HashMap<String, usize> = HashMap::with_capacity(count);
    for (index, device) in devices.iter().enumerate() {
        let id = device.instance_id.as_str();
        if !id.is_empty() {
            by_id.entry(id.to_ascii_lowercase()).or_insert(index);
        }
    }

    let mut parent: Vec<Option<usize>> = devices
        .iter()
        .enumerate()
        .map(|(index, device)| {
            device
                .parent
                .as_ref()
                .and_then(|id| by_id.get(&id.as_str().to_ascii_lowercase()).copied())
                .filter(|&parent| parent != index)
        })
        .collect();

    // Cut every parent cycle at the first node reached twice. This is
    // iterative and cannot recurse on long or cyclic chains.
    let mut state = vec![0u8; count];
    for start in 0..count {
        if state[start] == 2 {
            continue;
        }
        let mut path = Vec::new();
        let mut current = Some(start);
        while let Some(index) = current {
            match state[index] {
                0 => {
                    state[index] = 1;
                    path.push(index);
                    current = parent[index];
                }
                1 => {
                    // `index` is on the current path: break its cycle entry.
                    parent[index] = None;
                    current = None;
                }
                _ => current = None,
            }
        }
        for index in path {
            state[index] = 2;
        }
    }

    let visible: Vec<bool> = (0..count).map(|index| !hidden(index)).collect();

    // Nearest visible ancestor for each visible device.
    let mut visible_parent: Vec<Option<usize>> = vec![None; count];
    for index in 0..count {
        if !visible[index] {
            continue;
        }
        let mut ancestor = parent[index];
        let mut steps = 0usize;
        while let Some(candidate) = ancestor {
            if visible[candidate] {
                visible_parent[index] = Some(candidate);
                break;
            }
            if steps >= count {
                break;
            }
            steps += 1;
            ancestor = parent[candidate];
        }
    }

    // Depths over the visible parent links, computed without recursion.
    let mut depth: Vec<Option<usize>> = vec![None; count];
    for index in 0..count {
        if !visible[index] || depth[index].is_some() {
            continue;
        }
        let mut chain = Vec::new();
        let mut current = Some(index);
        while let Some(node) = current {
            if depth[node].is_some() || !visible[node] {
                break;
            }
            depth[node] = Some(usize::MAX);
            chain.push(node);
            current = visible_parent[node];
        }
        let mut next = current
            .and_then(|node| depth[node])
            .filter(|&value| value != usize::MAX)
            .map_or(0, |value| value.saturating_add(1));
        for node in chain.into_iter().rev() {
            depth[node] = Some(next.min(MAX_DEPTH));
            next = next.saturating_add(1);
        }
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut roots = Vec::new();
    for index in 0..count {
        if !visible[index] {
            continue;
        }
        match visible_parent[index] {
            Some(parent_index) => children[parent_index].push(index),
            None => roots.push(index),
        }
    }

    // Pre-order walk, visiting siblings in their input order.
    let mut nodes: Vec<TreeNode> = Vec::with_capacity(roots.len() + count);
    let mut position: Vec<Option<usize>> = vec![None; count];
    let mut stack: Vec<(usize, Option<usize>)> =
        roots.iter().rev().map(|&root| (root, None)).collect();
    while let Some((device, parent_position)) = stack.pop() {
        let node_position = nodes.len();
        position[device] = Some(node_position);
        nodes.push(TreeNode {
            device,
            parent: parent_position,
            depth: depth[device].unwrap_or(0).min(MAX_DEPTH),
            children: Vec::new(),
        });
        for &child in children[device].iter().rev() {
            stack.push((child, Some(node_position)));
        }
    }
    for node in &mut nodes {
        node.children = children[node.device]
            .iter()
            .filter_map(|&child| position[child])
            .collect();
    }

    DeviceTree { nodes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::{DeviceBus, DeviceKind, PrivateText};

    fn device(id: &str, parent: Option<&str>, software: bool) -> Device {
        Device {
            group: 0,
            kind: DeviceKind::Other,
            bus: DeviceBus::Usb,
            display_name: None,
            manufacturer: None,
            description: None,
            hardware_id: None,
            parent: parent.map(|value| PrivateText::new(value.to_owned())),
            instance_id: PrivateText::new(id.to_owned()),
            problem_code: None,
            software,
            driver: None,
            link: None,
        }
    }

    fn build(devices: &[Device], hide_software: bool) -> DeviceTree {
        let list: Vec<&Device> = devices.iter().collect();
        super::build(&list, |index| hide_software && devices[index].software)
    }

    fn order(tree: &DeviceTree) -> Vec<usize> {
        tree.nodes.iter().map(|node| node.device).collect()
    }

    #[test]
    fn parents_children_and_sibling_order_are_deterministic() {
        let devices = [
            device("root", None, false),
            device("child-b", Some("root"), false),
            device("child-a", Some("root"), false),
            device("grandchild", Some("child-a"), false),
        ];
        let tree = build(&devices, false);
        assert_eq!(order(&tree), vec![0, 1, 2, 3]);
        assert_eq!(tree.nodes[0].depth, 0);
        assert_eq!(tree.nodes[1].depth, 1);
        assert_eq!(tree.nodes[1].parent, Some(0));
        assert_eq!(tree.nodes[2].parent, Some(0));
        assert_eq!(tree.nodes[3].parent, Some(2));
        assert_eq!(tree.nodes[3].depth, 2);
        assert_eq!(tree.nodes[0].children, vec![1, 2]);
        assert_eq!(tree.nodes[2].children, vec![3]);
    }

    #[test]
    fn orphan_and_self_parent_are_top_level_and_every_device_appears_once() {
        let devices = [
            device("orphan", Some("missing"), false),
            device("self", Some("self"), false),
            device("root", None, false),
            device("child", Some("root"), false),
        ];
        let tree = build(&devices, false);
        assert_eq!(tree.nodes.len(), devices.len());
        let mut seen: Vec<usize> = order(&tree);
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3]);
        let depth_of = |device: usize| {
            tree.nodes
                .iter()
                .find(|node| node.device == device)
                .unwrap()
                .depth
        };
        assert_eq!(depth_of(0), 0);
        assert_eq!(depth_of(1), 0);
        assert_eq!(depth_of(2), 0);
        assert_eq!(depth_of(3), 1);
        for node in &tree.nodes {
            if let Some(parent) = node.parent {
                assert!(
                    tree.nodes[parent].children.contains(
                        &tree
                            .nodes
                            .iter()
                            .position(|candidate| candidate.device == node.device)
                            .unwrap()
                    )
                );
            }
        }
    }

    #[test]
    fn cycles_terminate_without_losing_devices() {
        let devices = [
            device("a", Some("b"), false),
            device("b", Some("a"), false),
            device("c", Some("c"), false),
            device("d", Some("a"), false),
        ];
        let tree = build(&devices, false);
        assert_eq!(tree.nodes.len(), devices.len());
        let mut seen: Vec<usize> = order(&tree);
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1, 2, 3]);
        // The cycle is broken at a deterministic place, so roots are fixed.
        let roots: Vec<usize> = tree
            .nodes
            .iter()
            .filter(|node| node.parent.is_none())
            .map(|node| node.device)
            .collect();
        assert_eq!(roots, vec![0, 2]);
        assert_eq!(
            tree.nodes
                .iter()
                .find(|node| node.device == 1)
                .unwrap()
                .parent,
            Some(0)
        );
        assert_eq!(
            tree.nodes
                .iter()
                .find(|node| node.device == 3)
                .unwrap()
                .parent,
            Some(0)
        );
    }

    #[test]
    fn hiding_software_lifts_visible_descendants_to_the_nearest_visible_ancestor() {
        let devices = [
            device("software-root", None, true),
            device("software-mid", Some("software-root"), true),
            device("visible-leaf", Some("software-mid"), false),
            device("visible-child", Some("software-root"), false),
            device("visible-root", None, false),
            device("visible-under-root", Some("visible-root"), false),
        ];
        let tree = build(&devices, true);
        assert_eq!(tree.nodes.len(), 4);
        let find = |device: usize| {
            tree.nodes
                .iter()
                .find(|node| node.device == device)
                .unwrap()
        };
        assert_eq!(find(2).parent, None);
        assert_eq!(find(2).depth, 0);
        assert_eq!(find(3).parent, None);
        assert_eq!(find(3).depth, 0);
        assert_eq!(
            find(5).parent,
            Some(tree.nodes.iter().position(|node| node.device == 4).unwrap())
        );
        assert_eq!(find(5).depth, 1);
        assert_eq!(order(&tree), vec![2, 3, 4, 5]);
    }

    #[test]
    fn depth_is_capped_and_every_device_still_appears_once() {
        let count = MAX_DEPTH + 12;
        let ids: Vec<String> = (0..count).map(|index| format!("n{index}")).collect();
        let devices: Vec<Device> = (0..count)
            .map(|index| {
                let parent = if index == 0 {
                    None
                } else {
                    Some(ids[index - 1].as_str())
                };
                device(&ids[index], parent, false)
            })
            .collect();
        let tree = build(&devices, false);
        assert_eq!(tree.nodes.len(), count);
        let mut seen: Vec<usize> = order(&tree);
        seen.sort_unstable();
        assert_eq!(seen, (0..count).collect::<Vec<_>>());
        for node in &tree.nodes {
            assert!(node.depth <= MAX_DEPTH);
            assert_eq!(node.depth, node.device.min(MAX_DEPTH));
        }
    }

    #[test]
    fn empty_input_builds_an_empty_tree() {
        assert!(build(&[], true).nodes.is_empty());
        assert!(build(&[], false).nodes.is_empty());
    }
}
