//! Paints only the parts of a window that have changed.
//!
//! A window used to be painted whole for every picture, even when only a button lit up. A graphics
//! chip does that in no time. Mesa's software renderer, which paints with the processor, spends most
//! of a picture's time on it. So a window remembers what its last picture was painted from, and the
//! next one paints only the parts where something else is drawn now.
//!
//! The last picture must still be in the buffer for that (`EGL_EXT_buffer_age`), and it must be known
//! where a draw call paints: its shader has to keep to the rectangles of its instances, as the vertex
//! functions of `DrawQuad` and `DrawText` do. In every case of doubt the window is painted whole, as
//! it is with `MAKEPAD_PAINT_WHOLE=1`.

use super::gl_sys::{self, LibGl};
use crate::{
    draw_list::{CxDrawKind, DrawListId},
    draw_shader::{CxDrawShaderMapping, CxDrawShaderOptions, DrawShaderId},
    geometry::GeometryId,
    makepad_math::Mat4f,
    texture::TextureId,
    uniform_buffer::UniformBufferId,
    Cx, DrawPassClearDepth, DrawPassId,
};
use std::sync::atomic::{AtomicU64, Ordering};

/// So many separate parts at most: each is a round of draw calls of its own.
const PARTS: usize = 3;

/// A part of a window in pixels, counted from its upper left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Part {
    pub fn whole(window: [i32; 2]) -> Part {
        Part { left: 0, top: 0, right: window[0], bottom: window[1] }
    }

    fn touches(&self, other: &Part) -> bool {
        self.left <= other.right
            && other.left <= self.right
            && self.top <= other.bottom
            && other.top <= self.bottom
    }

    fn with(&self, other: &Part) -> Part {
        Part {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn pixels(&self) -> i64 {
        (self.right - self.left) as i64 * (self.bottom - self.top) as i64
    }

    /// Nothing outside of this part of a window of this size gets painted from now on.
    pub fn limit_painting(&self, gl: &LibGl, window: [i32; 2]) {
        let (width, height) = (self.right - self.left, self.bottom - self.top);
        unsafe {
            if [width, height] == window {
                (gl.glDisable)(gl_sys::SCISSOR_TEST);
            } else {
                (gl.glEnable)(gl_sys::SCISSOR_TEST);
                (gl.glScissor)(self.left, window[1] - self.bottom, width, height);
            }
        }
    }
}

/// Where a draw call paints.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shown {
    /// Nobody can tell: its shader goes its own ways.
    #[default]
    Anywhere,
    /// It has no instances, or they are all out of sight.
    Nowhere,
    Within(Part),
}

impl Shown {
    fn and(self, other: Shown) -> Shown {
        match (self, other) {
            (Shown::Anywhere, _) | (_, Shown::Anywhere) => Shown::Anywhere,
            (Shown::Nowhere, shown) | (shown, Shown::Nowhere) => shown,
            (Shown::Within(a), Shown::Within(b)) => Shown::Within(a.with(&b)),
        }
    }

    pub fn reaches(&self, part: &Part) -> bool {
        match self {
            Shown::Anywhere => true,
            Shown::Nowhere => false,
            Shown::Within(shown) => shown.touches(part),
        }
    }
}

/// What the last picture of a window was painted from.
#[derive(Clone, Default)]
pub struct LastPicture {
    /// What holds for the whole window. Empty: the next picture is painted whole.
    window: Vec<u32>,
    /// The draw lists and their draw calls, in the order in which they are painted.
    steps: Vec<Step>,
}

impl LastPicture {
    /// Something was left out of this picture, so the next one cannot build on it.
    pub fn forget(&mut self) {
        self.window.clear();
    }
}

#[derive(Clone)]
struct Step {
    list: DrawListId,
    /// The draw call in this list, or none for the list itself.
    item: Option<usize>,
    look: Look,
    /// The bits of the instances' numbers: two of them are only equal if they look the same.
    instances: Vec<u32>,
    shown: Shown,
}

/// What the look of a draw call depends on besides its instances.
#[derive(Clone, Default)]
struct Look {
    shader: Option<DrawShaderId>,
    options: CxDrawShaderOptions,
    geometry: Option<GeometryId>,
    numbers: Vec<u32>,
    textures: Vec<(TextureId, u64)>,
    buffers: Vec<(UniformBufferId, u64)>,
}

/// A number for the new content of a texture that no content had before.
pub fn new_content() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Puts `now` in the place of `kept`, and tells whether it is the same.
fn keep<T: PartialEq>(kept: &mut Vec<T>, now: impl IntoIterator<Item = T>) -> bool {
    let mut same = true;
    let mut count = 0;
    for value in now {
        match kept.get_mut(count) {
            Some(old) if *old == value => (),
            Some(old) => {
                *old = value;
                same = false;
            }
            None => {
                kept.push(value);
                same = false;
            }
        }
        count += 1;
    }
    same &= kept.len() == count;
    kept.truncate(count);
    same
}

fn keep_one<T: PartialEq>(kept: &mut T, now: T) -> bool {
    let same = *kept == now;
    *kept = now;
    same
}

fn bits(numbers: &[f32]) -> &[u32] {
    // SAFETY: both have the same size and alignment, and any bits make a u32.
    unsafe { std::slice::from_raw_parts(numbers.as_ptr() as *const u32, numbers.len()) }
}

const QUAD: &str = "vec4 io_clip_and_transform_vertex(vec2 p_rect_pos, vec2 p_rect_size){
vec2 l_clipped = clamp((clamp(((vb_geom.pos * p_rect_size) + p_rect_pos), rustinst_draw_clip.xy, rustinst_draw_clip.zw) + unibuf_draw_list.view_shift), unibuf_draw_list.view_clip.xy, unibuf_draw_list.view_clip.zw);
var_pos = ((l_clipped - p_rect_pos) / p_rect_size);
var_world = (unibuf_draw_list.view_transform * vec4(l_clipped.x, l_clipped.y, (rustinst_draw_depth + unibuf_draw_call.zbias), 1.0));
return (unibuf_draw_pass.camera_projection[0] * (unibuf_draw_pass.camera_view[0] * var_world));";
const QUAD_VERTEX: &str = "io_clip_and_transform_vertex(rustinst_rect_pos, rustinst_rect_size);";
const TEXT_VERTEX: [&str; 2] = [
    "vec2 l_p = mix(rustinst_rect_pos, (rustinst_rect_pos + rustinst_rect_size), vb_geom.pos);
vec2 l_p_clipped = clamp((clamp(l_p, rustinst_draw_clip.xy, rustinst_draw_clip.zw) + unibuf_draw_list.view_shift), unibuf_draw_list.view_clip.xy, unibuf_draw_list.view_clip.zw);",
    "var_world = (unibuf_draw_list.view_transform * vec4(l_p_clipped.x, l_p_clipped.y, (rustinst_glyph_depth + unibuf_draw_call.zbias), 1.0));
vtx_pos = (unibuf_draw_pass.camera_projection[0] * (unibuf_draw_pass.camera_view[0] * var_world));",
];

/// Whether a vertex shader puts each instance into its rectangle, cut off as its draw list says.
/// The compiler writes the same function the same way every time.
pub fn keeps_to_rectangles(vertex: &str) -> bool {
    let Some(body) = vertex
        .split_once(" io_vertex(){")
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .map(|(body, _)| body)
    else {
        return false;
    };
    let positions = body.matches("vtx_pos").count();
    if body.contains(QUAD_VERTEX) {
        return vertex.contains(QUAD)
            && body.matches("io_clip_and_transform_vertex").count() == 1
            && (positions == 0 && body.contains(&format!("return {QUAD_VERTEX}"))
                || positions == 1 && body.contains(&format!("vtx_pos = {QUAD_VERTEX}")));
    }
    positions == 1 && TEXT_VERTEX.iter().all(|line| body.contains(line))
}

/// How the instances of a draw call turn into pixels of the window.
struct Place {
    rect_pos: usize,
    rect_size: usize,
    draw_clip: usize,
    /// Of the draw list: how far it is moved, and what cuts it off.
    shift: [f32; 2],
    clip: [f32; 4],
    window: Window,
}

#[derive(Clone, Copy)]
struct Window {
    offset: [f64; 2],
    scale: [f64; 2],
    size: [i32; 2],
}

impl Place {
    /// Where one instance paints. See the vertex functions above.
    fn of(&self, instance: &[u32]) -> Shown {
        let number = |slot: usize| f32::from_bits(instance[slot]);
        let (mut from, mut to) = ([0; 2], [0; 2]);
        for axis in 0..2 {
            let start = number(self.rect_pos + axis);
            let end = start + number(self.rect_size + axis);
            let (least, most) = (number(self.draw_clip + axis), number(self.draw_clip + 2 + axis));
            if !start.is_finite() || !end.is_finite() || least.is_nan() || most.is_nan() {
                return Shown::Anywhere;
            }
            let pixel = |edge: f32| {
                let edge = edge.max(least).min(most) + self.shift[axis];
                let edge = edge.max(self.clip[axis]).min(self.clip[2 + axis]) as f64;
                (edge - self.window.offset[axis]) * self.window.scale[axis]
            };
            let (start, end) = (pixel(start.min(end)), pixel(start.max(end)));
            // One more on each side: an edge between two pixels may count for either.
            from[axis] = (start.floor().max(1.0) as i32 - 1).min(self.window.size[axis]);
            to[axis] = (end.ceil().max(-1.0) as i32).saturating_add(1).min(self.window.size[axis]);
            if start >= end || from[axis] >= to[axis] {
                return Shown::Nowhere;
            }
        }
        Shown::Within(Part { left: from[0], top: from[1], right: to[0], bottom: to[1] })
    }

    fn of_all(&self, instances: &[u32], slots: usize) -> Shown {
        instances
            .chunks_exact(slots)
            .fold(Shown::Nowhere, |shown, instance| shown.and(self.of(instance)))
    }

    /// Where the instances paint that only one of two versions of a draw call has.
    fn of_changes(&self, old: &[u32], new: &[u32], slots: usize) -> Shown {
        let both = |shown: Shown, (old, new): (&[u32], &[u32])| {
            if old == new { shown } else { shown.and(self.of(old)).and(self.of(new)) }
        };
        if old.len() == new.len() {
            return old.chunks_exact(slots).zip(new.chunks_exact(slots)).fold(Shown::Nowhere, both);
        }
        let same = old.chunks_exact(slots).zip(new.chunks_exact(slots));
        let first = same.take_while(|(old, new)| old == new).count() * slots;
        let (old, new) = (&old[first..], &new[first..]);
        let same = old.rchunks_exact(slots).zip(new.rchunks_exact(slots));
        let last = same.take_while(|(old, new)| old == new).count() * slots;
        self.of_all(&old[..old.len() - last], slots).and(self.of_all(&new[..new.len() - last], slots))
    }
}

/// The parts that have to be painted again.
struct Changes {
    whole: bool,
    parts: Vec<Part>,
}

impl Changes {
    fn add(&mut self, shown: Shown) {
        match shown {
            Shown::Anywhere => self.whole = true,
            Shown::Nowhere => (),
            Shown::Within(mut part) => {
                // Parts never overlap: what lies in two of them would be painted twice.
                while let Some(index) = self.parts.iter().position(|other| other.touches(&part)) {
                    part = part.with(&self.parts.swap_remove(index));
                }
                self.parts.push(part);
            }
        }
    }

    /// Few parts: the two that together take the least more than each for itself become one.
    fn few(mut self, window: Part) -> Vec<Part> {
        while self.parts.len() > PARTS && !self.whole {
            let mut best = (i64::MAX, 0, 0);
            for a in 0..self.parts.len() {
                for b in 0..a {
                    let (one, other) = (&self.parts[a], &self.parts[b]);
                    let more = one.with(other).pixels() - one.pixels() - other.pixels();
                    if more < best.0 {
                        best = (more, a, b);
                    }
                }
            }
            let one = self.parts.swap_remove(best.1);
            let other = self.parts.swap_remove(best.2);
            self.add(Shown::Within(one.with(&other)));
        }
        let pixels: i64 = self.parts.iter().map(Part::pixels).sum();
        if self.whole || pixels > window.pixels() / 4 * 3 {
            return vec![window];
        }
        self.parts
    }
}

impl Cx {
    /// The parts of a window that its next picture has to paint. All else stays as it is.
    /// Every draw call of the window learns where it paints (`CxOsDrawCall::shown`).
    pub(crate) fn parts_to_paint(
        &mut self,
        draw_pass_id: DrawPassId,
        surface: usize,
        size: [i32; 2],
        holds_last_picture: bool,
    ) -> Vec<Part> {
        let mut last = std::mem::take(&mut self.passes[draw_pass_id].os.last_picture);
        let whole = Part::whole(size);
        let changes = self.changes_since(&mut last, draw_pass_id, surface, size);
        self.passes[draw_pass_id].os.last_picture = last;
        static PAINT_WHOLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let paint_whole = *PAINT_WHOLE.get_or_init(|| std::env::var_os("MAKEPAD_PAINT_WHOLE").is_some());
        let parts = if holds_last_picture && !paint_whole { changes.few(whole) } else { vec![whole] };
        crate::trace!("gl.parts", "last picture there: {holds_last_picture}, to paint: {parts:?}");
        parts
    }

    fn changes_since(
        &mut self,
        last: &mut LastPicture,
        draw_pass_id: DrawPassId,
        surface: usize,
        size: [i32; 2],
    ) -> Changes {
        let mut changes = Changes { whole: true, parts: Vec::new() };
        let pass = &self.passes[draw_pass_id];
        let dpi_factor = pass.dpi_factor.unwrap_or(1.0);
        let (Some(rect), Some(main_list)) =
            (self.get_pass_rect(draw_pass_id, dpi_factor), pass.main_draw_list_id)
        else {
            last.forget();
            return changes;
        };
        // As `set_ortho_matrix` maps it.
        let offset = rect.pos + pass.view_shift;
        let area = rect.size * pass.view_scale;
        let window = Window {
            offset: [offset.x, offset.y],
            scale: [size[0] as f64 / area.x, size[1] as f64 / area.y],
            size,
        };
        let mut uniforms = pass.pass_uniforms.clone();
        uniforms.time = 0.0; // whoever looks at it is painted every time
        let color = pass.clear_color;
        let depth = match pass.clear_depth {
            DrawPassClearDepth::InitWith(depth) | DrawPassClearDepth::ClearWith(depth) => depth,
        };
        let head = [surface as u32, (surface as u64 >> 32) as u32, size[0] as u32, size[1] as u32];
        let numbers = [color.x, color.y, color.z, color.w, depth, pass.zbias_step];
        let numbers = bits(&numbers).iter().chain(bits(uniforms.as_slice())).copied();
        changes.whole = !keep(&mut last.window, head.into_iter().chain(numbers))
            || pass.dont_clear
            || pass.keep_camera_matrix
            || pass.sploded.is_some()
            || !pass.color_textures.is_empty();

        let mut order = Vec::with_capacity(last.steps.len());
        self.order_of_painting(main_list, &mut order);
        changes.whole |= order.len() != last.steps.len();
        last.steps.truncate(order.len());
        let mut moved = Vec::new();
        for (index, (list, item)) in order.into_iter().enumerate() {
            if last.steps.get(index).is_none_or(|step| (step.list, step.item) != (list, item)) {
                // Another order also means other depths for all that follows.
                changes.whole = true;
                let step = Step {
                    list, item, look: Look::default(), instances: Vec::new(), shown: Shown::Nowhere,
                };
                match last.steps.get_mut(index) {
                    Some(place) => *place = step,
                    None => last.steps.push(step),
                }
            }
            let step = &mut last.steps[index];
            match item {
                None => {
                    // How deep its calls lie decides what covers what.
                    let list = &self.draw_lists[list];
                    let depth = [
                        list.reset_zbias as u32,
                        list.overlay_z_lift.to_bits(),
                        list.zbias_hold.map_or(0, |steps| steps + 1),
                    ];
                    changes.whole |= !keep(&mut step.instances, depth);
                    if !keep(&mut step.look.numbers, bits(list.draw_list_uniforms.as_slice()).iter().copied()) {
                        moved.push(step.list);
                    }
                }
                Some(item) => {
                    self.compare_draw_call(step, moved.contains(&list), &window, &mut changes);
                    self.draw_lists[list].draw_items[item].os.shown = step.shown;
                }
            }
        }
        changes
    }

    /// The draw lists and draw calls of a window, as `render_view_inner` goes through them.
    fn order_of_painting(&self, list_id: DrawListId, order: &mut Vec<(DrawListId, Option<usize>)>) {
        order.push((list_id, None));
        let list = &self.draw_lists[list_id];
        for index in 0..list.draw_item_order_len() {
            let Some(item) = list.draw_item_id_at_order_index(index) else {
                continue;
            };
            match &list.draw_items[item].kind {
                CxDrawKind::SubList(sub_list) if !self.draw_lists.is_id_freed(*sub_list) => {
                    self.order_of_painting(*sub_list, order)
                }
                CxDrawKind::DrawCall(_) => order.push((list_id, Some(item))),
                _ => (),
            }
        }
    }

    fn compare_draw_call(&self, step: &mut Step, moved: bool, window: &Window, changes: &mut Changes) {
        let list = &self.draw_lists[step.list];
        let Some(item) = step.item.map(|item| &list.draw_items[item]) else { return };
        let Some(call) = item.kind.draw_call() else { return };
        let shader = &self.draw_shaders.shaders[call.draw_shader_id.index];
        let mapping = &shader.mapping;

        let look = &mut step.look;
        let mut same = !moved;
        same &= keep_one(&mut look.shader, Some(call.draw_shader_id));
        same &= keep_one(&mut look.geometry, call.geometry_id);
        if look.options != call.options {
            look.options.clone_from(&call.options);
            same = false;
        }
        let uniforms = mapping.dyn_uniforms.total_slots.min(call.dyn_uniforms.len());
        let generation = mapping.scope_uniforms_gen;
        let numbers = [generation as u32, (generation >> 32) as u32, shader.os_shader_id.is_some() as u32];
        let uniforms = bits(&call.dyn_uniforms[..uniforms]).iter().copied();
        same &= keep(&mut look.numbers, numbers.into_iter().chain(uniforms));
        let textures = call.texture_slots.iter().take(mapping.textures.len()).flatten();
        same &= keep(&mut look.textures, textures.map(|texture| {
            let id = texture.texture_id();
            let texture = &self.textures[id];
            let waits = texture.format.is_vec() && !texture.updated().is_empty();
            // Only the content of these is known to change through this backend alone.
            let known = texture.format.is_vec() || texture.format.is_render();
            (id, if waits || !known { new_content() } else { texture.os.content })
        }));
        same &= keep(&mut look.buffers, call.uniform_buffer_slots.iter().flatten().map(|buffer| {
            let id = buffer.uniform_buffer_id();
            (id, self.uniform_buffers[id].generation)
        }));
        same &= call.geometry_id.is_none_or(|id| !self.geometries[id].dirty);

        // Such instances live elsewhere. The shell's pages have none.
        if item.retained_instances.is_some() || item.shared.is_some() {
            step.shown = Shown::Anywhere;
            changes.whole = true;
            return;
        }
        let slots = mapping.instances.total_slots;
        let now = bits(item.instances.as_deref().unwrap_or_default());
        if same && now == step.instances {
            if mapping.uses_time {
                changes.add(step.shown);
            }
            return;
        }
        let place = self.place_of(call.geometry_id, call.draw_shader_id, mapping, step.list, window);
        let shown = match &place {
            _ if now.is_empty() || slots == 0 => Shown::Nowhere,
            Some(place) => place.of_all(now, slots),
            None => Shown::Anywhere,
        };
        match &place {
            Some(place) if same && !mapping.uses_time && slots != 0 => {
                changes.add(place.of_changes(&step.instances, now, slots));
            }
            _ => {
                changes.add(step.shown);
                changes.add(shown);
            }
        }
        step.instances.clear();
        step.instances.extend_from_slice(now);
        step.shown = shown;
    }

    /// How the instances of a draw call turn into pixels, if that is known.
    fn place_of(
        &self,
        geometry: Option<GeometryId>,
        shader: DrawShaderId,
        mapping: &CxDrawShaderMapping,
        list: DrawListId,
        window: &Window,
    ) -> Option<Place> {
        let shader = &self.draw_shaders.os_shaders[self.draw_shaders.shaders[shader.index].os_shader_id?];
        let uniforms = &self.draw_lists[list].draw_list_uniforms;
        let corners = self.geometries[geometry?].vertices.as_f32()?;
        let a_square = corners.len() == 8 && corners.iter().all(|corner| (0.0..=1.0).contains(corner));
        let (clip, shift) = (uniforms.view_clip, uniforms.view_shift);
        let clip = [clip.x, clip.y, clip.z, clip.w];
        let as_it_is = uniforms.view_transform.v == Mat4f::identity().v
            && shift.x.is_finite() && shift.y.is_finite() && !clip.iter().any(|edge| edge.is_nan());
        if !shader.keeps_to_rectangles || !a_square || !as_it_is {
            return None;
        }
        Some(Place {
            rect_pos: mapping.rect_pos?,
            rect_size: mapping.rect_size?,
            draw_clip: mapping.draw_clip?,
            shift: [shift.x, shift.y],
            clip,
            window: *window,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [i32; 2] = [300, 600];

    fn part(left: i32, top: i32, right: i32, bottom: i32) -> Part {
        Part { left, top, right, bottom }
    }

    /// Three pixels for each point; an instance is its rectangle and what cuts it off.
    fn place() -> Place {
        Place {
            rect_pos: 0,
            rect_size: 2,
            draw_clip: 4,
            shift: [0.0, 0.0],
            clip: [0.0, 0.0, 100.0, 200.0],
            window: Window { offset: [0.0, 0.0], scale: [3.0, 3.0], size: SIZE },
        }
    }

    fn instance(left: f32, top: f32, width: f32, height: f32) -> [u32; 8] {
        let numbers = [left, top, width, height, -1000.0, -1000.0, 1000.0, 1000.0];
        std::array::from_fn(|slot| bits(&numbers)[slot])
    }

    #[test]
    fn an_instance_paints_its_rectangle_and_one_pixel_around() {
        assert_eq!(place().of(&instance(10.0, 20.0, 5.0, 5.0)), Shown::Within(part(29, 59, 46, 76)));
        // Half a pixel belongs to the picture as well.
        assert_eq!(place().of(&instance(10.5, 20.0, 5.0, 5.0)), Shown::Within(part(30, 59, 48, 76)));
        assert_eq!(place().of(&instance(-10.0, -10.0, 500.0, 500.0)), Shown::Within(part(0, 0, 300, 600)));
        assert_eq!(place().of(&instance(15.0, 25.0, -5.0, -5.0)), Shown::Within(part(29, 59, 46, 76)));
        for out_of_sight in [instance(10.0, 300.0, 5.0, 5.0), instance(-9.0, 5.0, 5.0, 5.0), instance(5.0, 5.0, 0.0, 9.0)] {
            assert_eq!(place().of(&out_of_sight), Shown::Nowhere);
        }
        assert_eq!(place().of(&instance(f32::NAN, 0.0, 5.0, 5.0)), Shown::Anywhere);
    }

    #[test]
    fn a_draw_list_moves_and_cuts_off() {
        let mut scrolled = place();
        scrolled.shift = [0.0, -10.0];
        scrolled.clip = [0.0, 12.0, 100.0, 200.0];
        assert_eq!(scrolled.of(&instance(10.0, 20.0, 5.0, 5.0)), Shown::Within(part(29, 35, 46, 46)));
        assert_eq!(scrolled.of(&instance(10.0, 10.0, 5.0, 5.0)), Shown::Nowhere);
    }

    #[test]
    fn only_what_differs_is_painted_again() {
        let (a, b, c) = (instance(0.0, 0.0, 9.0, 9.0), instance(20.0, 20.0, 9.0, 9.0), instance(50.0, 50.0, 9.0, 9.0));
        let (old, new) = ([a, b].concat(), [a, c].concat());
        let changed = |old: &[u32], new: &[u32]| place().of_changes(old, new, 8);
        assert_eq!(changed(&old, &old), Shown::Nowhere);
        assert_eq!(changed(&old, &new), Shown::Within(part(59, 59, 178, 178)));
        // One more in the middle, and one less: the others are the same ones.
        let more = [a, b, c].concat();
        assert_eq!(changed(&new, &more), Shown::Within(part(59, 59, 88, 88)));
        assert_eq!(changed(&more, &new), Shown::Within(part(59, 59, 88, 88)));
        assert_eq!(changed(&[], &old), place().of_all(&old, 8));
    }

    #[test]
    fn parts_never_overlap_and_stay_few() {
        let mut changes = Changes { whole: false, parts: Vec::new() };
        for index in 0..5 {
            changes.add(Shown::Within(part(index * 40, 0, index * 40 + 10, 10)));
        }
        changes.add(Shown::Within(part(5, 5, 15, 15)));
        changes.add(Shown::Nowhere);
        assert_eq!(changes.parts.len(), 5);
        let parts = changes.few(Part::whole(SIZE));
        assert_eq!(parts.len(), PARTS);
        for (index, one) in parts.iter().enumerate() {
            assert!(parts[..index].iter().all(|other| !one.touches(other)), "{parts:?}");
        }
        // Everything that was added is in one of them.
        for index in 0..5 {
            assert!(parts.iter().any(|one| one.with(&part(index * 40, 0, index * 40 + 10, 10)) == *one));
        }
    }

    #[test]
    fn a_window_that_changed_almost_everywhere_or_in_doubt_is_painted_whole() {
        let window = Part::whole(SIZE);
        let mut most = Changes { whole: false, parts: Vec::new() };
        most.add(Shown::Within(part(0, 0, 300, 500)));
        assert_eq!(most.few(window), [window]);
        let mut doubt = Changes { whole: false, parts: Vec::new() };
        doubt.add(Shown::Anywhere);
        assert_eq!(doubt.few(window), [window]);
        assert_eq!(Changes { whole: false, parts: Vec::new() }.few(window), []);
    }

    #[test]
    fn a_vertex_shader_is_trusted_only_as_the_compiler_writes_it() {
        let quad = |body: &str| format!("{QUAD}\n}}\nvec4 io_vertex(){{\n{body}\n}}\n");
        assert!(keeps_to_rectangles(&quad(&format!("return {QUAD_VERTEX}"))));
        assert!(keeps_to_rectangles(&quad(&format!("vtx_pos = {QUAD_VERTEX}"))));
        assert!(!keeps_to_rectangles(&quad(&format!("vtx_pos = {QUAD_VERTEX}\nvtx_pos.x += 1.0;"))));
        assert!(!keeps_to_rectangles(&quad("return io_clip_and_transform_vertex(l_other, rustinst_rect_size);")));
        assert!(!keeps_to_rectangles(&quad(&format!("return {QUAD_VERTEX}")).replace("* p_rect_size)", "* 2.0)")));
        assert!(keeps_to_rectangles(&format!("vec4 io_vertex(){{\n{}\n}}\n", TEXT_VERTEX.join("\n"))));
        assert!(!keeps_to_rectangles("void main(){}"));
    }

    #[test]
    fn what_was_kept_tells_whether_it_is_the_same() {
        let mut kept = vec![1, 2, 3];
        assert!(keep(&mut kept, [1, 2, 3]));
        assert!(!keep(&mut kept, [1, 2]));
        assert!(!keep(&mut kept, [1, 2, 4]));
        assert!(!keep(&mut kept, [1, 2, 4, 5]));
        assert_eq!(kept, [1, 2, 4, 5]);
    }
}
