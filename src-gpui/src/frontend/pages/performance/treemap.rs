//! The memory view's optional treemap: processes combined by application,
//! each tile's area proportional to its current private working set. Small
//! tiles and entries beyond the cap fold into one “other” tile.
use super::*;
use std::collections::HashMap;

/// One rectangle of a treemap, in logical pixels from its top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TileRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One tile's data before layout.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MemoryTile {
    /// The process row key to select when the tile is clicked; none for the
    /// folded “other” tile.
    pub key: Option<String>,
    /// Its display name; none for the folded “other” tile.
    pub label: Option<String>,
    /// Private working set in bytes.
    pub bytes: f64,
    /// How many processes the folded tile holds; zero for a real tile.
    pub folded: usize,
}

/// Groups positive private working sets by application, in descending order,
/// folding entries under `min_share` of the total or beyond `max_items` into
/// one “other” tile.
pub(super) fn memory_tiles(snapshot: &Value, max_items: usize, min_share: f64) -> Vec<MemoryTile> {
    struct Group {
        key: String,
        label: String,
        bytes: f64,
        representative_bytes: f64,
    }
    let mut groups: HashMap<String, Group> = HashMap::new();
    for process in values(&snapshot["processes"]) {
        let bytes = number(process, "privateWs");
        if !bytes.is_finite() || bytes <= 0. {
            continue;
        }
        let key = model::application_key(process);
        let group = groups.entry(key).or_insert_with(|| Group {
            key: model::identity(process),
            label: model::title(process),
            bytes: 0.,
            representative_bytes: -1.,
        });
        group.bytes += bytes;
        // The process using the most memory represents the tile; its row
        // key opens its details.
        if bytes > group.representative_bytes {
            group.key = model::identity(process);
            group.label = model::title(process);
            group.representative_bytes = bytes;
        }
    }
    let total: f64 = groups.values().map(|group| group.bytes).sum();
    if total <= 0. {
        return Vec::new();
    }
    let mut tiles: Vec<MemoryTile> = groups
        .into_values()
        .map(|group| MemoryTile {
            key: Some(group.key),
            label: Some(group.label),
            bytes: group.bytes,
            folded: 0,
        })
        .collect();
    tiles.sort_by(|a, b| {
        b.bytes
            .total_cmp(&a.bytes)
            .then_with(|| a.label.cmp(&b.label))
    });
    let mut kept = Vec::new();
    let mut folded_bytes = 0.;
    let mut folded_count = 0;
    for (index, tile) in tiles.into_iter().enumerate() {
        if index < max_items && tile.bytes / total >= min_share {
            kept.push(tile);
        } else {
            folded_bytes += tile.bytes;
            folded_count += 1;
        }
    }
    if folded_count > 0 && folded_bytes > 0. {
        kept.push(MemoryTile {
            key: None,
            label: None,
            bytes: folded_bytes,
            folded: folded_count,
        });
    }
    kept
}

/// Worst width-to-height ratio of a row of `areas` laid along `side`.
fn worst(areas: &[f64], side: f32) -> f32 {
    let sum: f64 = areas.iter().sum();
    let max = areas.iter().copied().fold(f64::MIN, f64::max);
    let min = areas.iter().copied().fold(f64::MAX, f64::min);
    if sum <= 0. || side <= 0. || min <= 0. {
        return f32::INFINITY;
    }
    let side = f64::from(side);
    let sum2 = sum * sum;
    let side2 = side * side;
    (side2 * max / sum2).max(sum2 / (side2 * min)) as f32
}

fn layout(areas: &[f64], rect: TileRect, out: &mut Vec<TileRect>) {
    if areas.is_empty() {
        return;
    }
    if areas.len() == 1 {
        out.push(rect);
        return;
    }
    if rect.w <= 0. || rect.h <= 0. {
        out.extend(std::iter::repeat_n(
            TileRect {
                x: rect.x,
                y: rect.y,
                w: 0.,
                h: 0.,
            },
            areas.len(),
        ));
        return;
    }
    let side = rect.w.min(rect.h);
    let mut split = 1;
    let mut best = worst(&areas[..1], side);
    while split < areas.len() {
        let candidate = worst(&areas[..=split], side);
        if candidate > best {
            break;
        }
        best = candidate;
        split += 1;
    }
    let row = &areas[..split];
    let sum: f64 = row.iter().sum();
    let sum = sum as f32;
    if rect.w >= rect.h {
        let thickness = if rect.h > 0. { sum / rect.h } else { 0. };
        let mut y = rect.y;
        for area in row {
            let height = if thickness > 0. {
                (*area as f32) / thickness
            } else {
                0.
            };
            out.push(TileRect {
                x: rect.x,
                y,
                w: thickness,
                h: height,
            });
            y += height;
        }
        layout(
            &areas[split..],
            TileRect {
                x: rect.x + thickness,
                y: rect.y,
                w: (rect.w - thickness).max(0.),
                h: rect.h,
            },
            out,
        );
    } else {
        let thickness = if rect.w > 0. { sum / rect.w } else { 0. };
        let mut x = rect.x;
        for area in row {
            let width = if thickness > 0. {
                (*area as f32) / thickness
            } else {
                0.
            };
            out.push(TileRect {
                x,
                y: rect.y,
                w: width,
                h: thickness,
            });
            x += width;
        }
        layout(
            &areas[split..],
            TileRect {
                x: rect.x,
                y: rect.y + thickness,
                w: rect.w,
                h: (rect.h - thickness).max(0.),
            },
            out,
        );
    }
}

/// Lays out values in input order; each rectangle's area is proportional to
/// its value and the rectangles fill `width` × `height` without overlapping.
pub(super) fn squarify(values: &[f64], width: f32, height: f32) -> Vec<TileRect> {
    if values.is_empty() || width <= 0. || height <= 0. {
        return Vec::new();
    }
    let total: f64 = values.iter().copied().filter(|v| *v > 0.).sum();
    if total <= 0. {
        return Vec::new();
    }
    let scale = f64::from(width) * f64::from(height) / total;
    let areas: Vec<f64> = values
        .iter()
        .map(|value| if *value > 0. { value * scale } else { 0. })
        .collect();
    let mut out = Vec::with_capacity(areas.len());
    layout(
        &areas,
        TileRect {
            x: 0.,
            y: 0.,
            w: width,
            h: height,
        },
        &mut out,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::{memory_tiles, squarify};
    use serde_json::json;

    #[test]
    fn tiles_group_by_application_and_fold_small_entries() {
        let snapshot = json!({"processes": [
            {"pid": 1, "name": "a", "path": "C:\\a.exe", "privateWs": 60.0},
            {"pid": 2, "name": "a", "path": "C:\\a.exe", "privateWs": 30.0},
            {"pid": 3, "name": "b", "path": "C:\\b.exe", "privateWs": 60.0},
            {"pid": 4, "name": "c", "path": "C:\\c.exe", "privateWs": 5.0},
            {"pid": 5, "name": "d", "path": "C:\\d.exe", "privateWs": 5.0},
            {"pid": 6, "name": "zero", "path": "C:\\z.exe", "privateWs": 0.0}
        ]});
        let tiles = memory_tiles(&snapshot, 2, 0.1);
        assert_eq!(tiles.len(), 3);
        assert_eq!(tiles[0].label.as_deref(), Some("a"));
        assert_eq!(tiles[0].bytes, 90.0);
        assert_eq!(
            tiles[0].key.as_deref(),
            Some(&*super::model::identity(&snapshot["processes"][0]))
        );
        assert_eq!(tiles[1].label.as_deref(), Some("b"));
        let other = tiles.last().unwrap();
        assert_eq!(other.label, None);
        assert_eq!(other.folded, 2);
        assert_eq!(other.bytes, 10.0);
    }

    #[test]
    fn treemap_areas_match_values_and_stay_inside_the_frame() {
        let values = [50.0, 25.0, 12.5, 12.5];
        let rects = squarify(&values, 400., 200.);
        assert_eq!(rects.len(), 4);
        let total = 400.0_f32 * 200.;
        for (value, rect) in values.iter().zip(&rects) {
            let area = rect.w * rect.h;
            let expected = total * *value as f32 / 100.;
            assert!((area - expected).abs() < 0.01, "{area} != {expected}");
            assert!(rect.x >= -0.01 && rect.y >= -0.01);
            assert!(rect.x + rect.w <= 400.01);
            assert!(rect.y + rect.h <= 200.01);
        }
        // No two rectangles overlap beyond rounding.
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let overlap = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let overlap_y = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(overlap <= 0.01 || overlap_y <= 0.01);
            }
        }
    }

    #[test]
    fn empty_or_invalid_inputs_produce_no_tiles() {
        assert!(squarify(&[], 400., 200.).is_empty());
        assert!(squarify(&[0., 0.], 400., 200.).is_empty());
        assert!(squarify(&[1.], 0., 200.).is_empty());
        let snapshot = json!({"processes": []});
        assert!(memory_tiles(&snapshot, 12, 0.01).is_empty());
    }
}
