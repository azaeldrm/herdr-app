// HERDR: animated images the window plays by itself (see `Window::paint_image_animation`).
use crate::{
    AtlasTile, Bounds, DevicePixels, Pixels, PolychromeSprite, RenderImage, Scene,
    SpriteAnimationId, point, size,
};
use std::{sync::Arc, time::Duration};

/// Delays shorter than this are played as [`DEFAULT_DELAY`], as browsers do.
const SHORTEST_DELAY: Duration = Duration::from_millis(10);
const DEFAULT_DELAY: Duration = Duration::from_millis(100);

/// When each frame of an animated image ends, from the start of its loop.
pub(crate) struct Timeline {
    ends: Box<[Duration]>,
    shortest: Duration,
}

impl Timeline {
    pub(crate) fn new(delays: impl Iterator<Item = Duration>) -> Self {
        let mut end = Duration::ZERO;
        let mut shortest = Duration::MAX;
        let ends = delays
            .map(|delay| {
                let delay = if delay < SHORTEST_DELAY {
                    DEFAULT_DELAY
                } else {
                    delay
                };
                shortest = shortest.min(delay);
                end += delay;
                end
            })
            .collect();
        Self { ends, shortest }
    }

    /// The frame shown `elapsed` into the animation, which loops forever, and how long it stays.
    /// `None` when there is nothing to animate.
    pub(crate) fn at(&self, elapsed: Duration) -> Option<(usize, Duration)> {
        let total = self.ends.last().filter(|_| self.ends.len() > 1)?;
        let at = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
        let frame = self.ends.partition_point(|end| *end <= at);
        Some((frame, self.ends[frame] - at))
    }
}

/// An image sprite whose atlas tile the window changes to the current frame's before it presents
/// the scene, so the scene can be presented again without being redrawn.
#[derive(Clone)]
pub(crate) struct ImageAnimation {
    image: Arc<RenderImage>,
    visible_bounds: Bounds<Pixels>,
    image_bounds: Bounds<Pixels>,
    sprite_index: usize,
    /// The frame whose tile the sprite holds. `None` after a replay, which brings back the tile
    /// the sprite was painted with.
    shown: Option<usize>,
}

impl ImageAnimation {
    pub(crate) fn new(
        image: Arc<RenderImage>,
        visible_bounds: Bounds<Pixels>,
        image_bounds: Bounds<Pixels>,
        frame: usize,
    ) -> Self {
        Self {
            image,
            visible_bounds,
            image_bounds,
            sprite_index: usize::MAX,
            shown: Some(frame),
        }
    }

    /// This animation for a sprite replayed from an earlier scene.
    pub(crate) fn replayed(&self) -> Self {
        Self {
            shown: None,
            ..self.clone()
        }
    }
}

impl Scene {
    /// Inserts an image sprite that [`Self::advance_image_animations`] keeps at its current frame.
    pub(crate) fn insert_animated_image(
        &mut self,
        mut sprite: PolychromeSprite,
        animation: ImageAnimation,
    ) {
        sprite.animation = SpriteAnimationId::new(self.image_animations.len());
        if self.try_insert_primitive(sprite.into()) {
            self.image_animations.push(animation);
        }
    }

    /// Tells each image animation where sorting put its sprite.
    pub(crate) fn locate_image_animations(&mut self) {
        if self.image_animations.is_empty() {
            return;
        }
        for (index, sprite) in self.polychrome_sprites.iter().enumerate() {
            if let Some(animation) = self.image_animations.get_mut(sprite.animation.index()) {
                animation.sprite_index = index;
            }
        }
    }

    /// Moves every animated image to the frame it's on `elapsed` into the app's synced animation
    /// clock, with the tile `tile` answers for that frame. Returns the frames that were replaced.
    pub(crate) fn advance_image_animations(
        &mut self,
        elapsed: Duration,
        mut tile: impl FnMut(&Arc<RenderImage>, usize) -> Option<AtlasTile>,
    ) -> Vec<(Arc<RenderImage>, usize)> {
        let mut replaced = Vec::new();
        for animation in &mut self.image_animations {
            let Some((frame, _)) = animation.image.timeline().at(elapsed) else {
                continue;
            };
            if animation.shown == Some(frame) {
                continue;
            }
            let Some(sprite) = self.polychrome_sprites.get_mut(animation.sprite_index) else {
                continue;
            };
            let Some(tile) = tile(&animation.image, frame) else {
                continue;
            };
            sprite.tile = crop_tile(tile, animation.visible_bounds, animation.image_bounds);
            if let Some(shown) = animation.shown.replace(frame) {
                replaced.push((animation.image.clone(), shown));
            }
        }
        replaced
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn animated_image_frames(&self) -> Vec<usize> {
        self.image_animations
            .iter()
            .filter_map(|animation| animation.shown)
            .collect()
    }

    /// How long after `elapsed` the first animated image changes frame, and the shortest time any
    /// of them shows one. `None` when no image is animated.
    pub(crate) fn next_image_frame(&self, elapsed: Duration) -> Option<(Duration, Duration)> {
        self.image_animations
            .iter()
            .filter_map(|animation| {
                let timeline = animation.image.timeline();
                Some((timeline.at(elapsed)?.1, timeline.shortest))
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
    }
}

/// The part of an image's `tile` that shows in `visible_bounds` when the whole image covers
/// `image_bounds`.
pub(crate) fn crop_tile(
    tile: AtlasTile,
    visible_bounds: Bounds<Pixels>,
    image_bounds: Bounds<Pixels>,
) -> AtlasTile {
    if visible_bounds == image_bounds {
        return tile;
    }
    let x_offset_ratio =
        (visible_bounds.origin.x - image_bounds.origin.x) / image_bounds.size.width;
    let y_offset_ratio =
        (visible_bounds.origin.y - image_bounds.origin.y) / image_bounds.size.height;
    let width_ratio = visible_bounds.size.width / image_bounds.size.width;
    let height_ratio = visible_bounds.size.height / image_bounds.size.height;

    let tile_origin_x = tile.bounds.origin.x.0;
    let tile_origin_y = tile.bounds.origin.y.0;
    let tile_width = tile.bounds.size.width.0;
    let tile_height = tile.bounds.size.height.0;

    let sub_origin_x = tile_origin_x + (x_offset_ratio * tile_width as f32).round() as i32;
    let sub_origin_y = tile_origin_y + (y_offset_ratio * tile_height as f32).round() as i32;
    let sub_width = (width_ratio * tile_width as f32).round() as i32;
    let sub_height = (height_ratio * tile_height as f32).round() as i32;

    let max_x = tile_origin_x + tile_width;
    let max_y = tile_origin_y + tile_height;

    let clamped_origin_x = sub_origin_x.clamp(tile_origin_x, max_x);
    let clamped_origin_y = sub_origin_y.clamp(tile_origin_y, max_y);
    let clamped_width = sub_width.min(max_x - clamped_origin_x).max(0);
    let clamped_height = sub_height.min(max_y - clamped_origin_y).max(0);

    AtlasTile {
        bounds: Bounds {
            origin: point(
                DevicePixels(clamped_origin_x),
                DevicePixels(clamped_origin_y),
            ),
            size: size(DevicePixels(clamped_width), DevicePixels(clamped_height)),
        },
        ..tile
    }
}
