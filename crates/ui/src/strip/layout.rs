//! Where the strip's tiles sit: pure arithmetic over tile sizes and the panel
//! width, so it is unit-tested apart from the view.
//!
//! The content is the panel less [`EDGE_PADDING`] on each side, `W`. A quarter
//! tile is `(W - 3 * STRIP_GAP) / 4` wide, a single one `(W - STRIP_GAP) / 2`
//! and a double one `W`: four quarters, two singles or one double fill the
//! content width, and two quarters with the gap between them are one single,
//! so tiles of every size line up. The scroll viewport is the whole panel:
//! the tile after them starts in the right margin and peeks in.

use tomakast_core::WidgetSize;

use crate::theme::{EDGE_PADDING, STRIP_GAP};

/// One tile's place in the strip's scrolled content, in logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TileSlot {
    /// From the content's left edge.
    pub x: f32,
    pub width: f32,
}

/// The width of a tile of `size` in a panel `panel_width` wide.
pub(crate) fn tile_width(size: WidgetSize, panel_width: f32) -> f32 {
    let content = panel_width - 2. * EDGE_PADDING;
    match size {
        WidgetSize::Quarter => (content - 3. * STRIP_GAP) / 4.,
        WidgetSize::Single => (content - STRIP_GAP) / 2.,
        WidgetSize::Double => content,
    }
}

/// The slots of tiles of `sizes`, in order, for a panel `panel_width` wide:
/// the first at [`EDGE_PADDING`], each next [`STRIP_GAP`] after the last.
pub(crate) fn slots(sizes: &[WidgetSize], panel_width: f32) -> Vec<TileSlot> {
    let mut x = EDGE_PADDING;
    sizes
        .iter()
        .map(|&size| {
            let slot = TileSlot {
                x,
                width: tile_width(size, panel_width),
            };
            x += slot.width + STRIP_GAP;
            slot
        })
        .collect()
}

/// The width of the scrolled content: the slots and [`EDGE_PADDING`] after
/// the last one; 0 for no slots.
pub(crate) fn content_width(slots: &[TileSlot]) -> f32 {
    slots
        .last()
        .map_or(0., |last| last.x + last.width + EDGE_PADDING)
}

/// The indices of the slots that show, even in part, in a viewport
/// `viewport` wide scrolled `offset` (≥ 0) to the right: the tiles on screen
/// and the peeking ones.
pub(crate) fn visible(slots: &[TileSlot], offset: f32, viewport: f32) -> Vec<usize> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.x < offset + viewport && slot.x + slot.width > offset)
        .map(|(ix, _)| ix)
        .collect()
}

/// The scroll offset that puts slot `ix` at the content edge
/// ([`EDGE_PADDING`] from the viewport's left), clamped to the scroll range.
pub(crate) fn offset_for(slots: &[TileSlot], ix: usize, viewport: f32) -> f32 {
    let Some(slot) = slots.get(ix) else {
        return 0.;
    };
    let max = (content_width(slots) - viewport).max(0.);
    (slot.x - EDGE_PADDING).clamp(0., max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use WidgetSize::Single;

    #[test]
    fn offset_for_clamps_to_the_scroll_range() {
        let slots = slots(&[Single, Single, Single], 750.);
        // Slot 2 at 742: 726 would scroll past 1113 - 750 = 363.
        assert_eq!(content_width(&slots), 1113.);
        assert_eq!(offset_for(&slots, 2, 750.), 363.);
    }
}
