//! Dragging GuiObjects with the mouse (port of `runtime/input/drag.luau`): legacy
//! GuiObject.Draggable and UIDragDetector.
//!
//! Measured (tools/interaction/experiments/drag.mjs, drag2.mjs, drag3.mjs):
//!   - Draggable (Active = true, Draggable = true): pressing it fires DragBegin(Position) before
//!     InputBegan; every move sets Position = start Position + (mouse - press point) in offset;
//!     releasing fires DragStopped(x, y) before InputEnded. Works in edit mode. Every Draggable object a
//!     press reaches is dragged; a dragged button is clicked but not activated (0.747 client, T2).
//!   - UIDragDetector does nothing in Studio edit mode, which is where UI Labs stories run. In play
//!     mode, measured in a 0.747 client (mouse input through VirtualInputManager, notes/interaction.md
//!     "Dragging"): the detector's parent takes a left press like a button, whatever it is (DragStart(position)
//!     before the objects' InputBegan, gameProcessed true; a GuiButton parent is no button to the mouse:
//!     no MouseButton1Down, click or activation); every move fires DragContinue(position) and translates by the whole mouse delta from
//!     the press (no threshold): TranslatePlane, TranslateLine along DragAxis, ResponseStyle Offset /
//!     Scale (of the parent's size) / CustomOffset / CustomScale (DragUDim2 only), Min/MaxDragTranslation,
//!     BoundingUI, the parent's UIScale; Rotate turns the parent by the angle the mouse swept about its
//!     centre (DragRotation). DragEnd(position) at the release.
//!
//! From Roblox's documentation (UIDragDetector, ui/ui-drag-detectors), not measured: ReferenceUIInstance, DragStyle
//! Scriptable, AddConstraintFunction, DragSpace and DragRelativity, BoundingBehavior, the order of the limits,
//! and writing DragUDim2 / DragRotation between drags (GetReferencePosition / GetReferenceRotation are the engine's). A move makes a
//! [`Motion`]; the constraint functions change it in their order, then the limits and the BoundingUI, and the
//! ResponseStyle applies it.

use std::rc::Rc;

use mlua::prelude::*;
use rbx_dom_weak::types as dom;

use super::{Cx, Input, clamp, method, vector2, walk::Ranks};
use crate::engine::{
    ClassId, Engine, InstanceId,
    lua::{Flow, convert, globals, none, raise, types, values},
    services::{Behaviors, SetterFn},
    signal::{ConnectionId, SignalId},
    value::Value,
};

#[derive(Clone, Copy, Debug)]
pub struct Active {
    pub target: InstanceId,
    pub detector: Option<InstanceId>,
    start_x: f64,
    start_y: f64,
    start_position: dom::UDim2,
    start_rotation: f64,
    /// The target's box when the drag began (a UIDragDetector's)
    start_box: Space,
    /// The whole target has been inside the BoundingUI (BoundingBehavior Automatic)
    contained: bool,
    /// Where the target was when the drag began: its parent, and the instance its ancestors end in
    home: (Option<InstanceId>, InstanceId),
    /// Where the mouse last dragged it
    last: (f64, f64),
    /// Where the canvas of the ScreenGui it lays out in starts on the screen, when the drag began: a UIDragDetector reports
    /// the pointer from there ([`at`])
    origin: (f64, f64),
}

fn udim2_of(value: Option<Value>) -> dom::UDim2 {
    value.and_then(|v| v.as_udim2()).unwrap_or(dom::UDim2::new(dom::UDim::new(0.0, 0), dom::UDim::new(0.0, 0)))
}

/// Whether `id` has an enabled UIDragDetector that takes input (none does in edit mode). Such an object counts as Active for
/// the mouse, whatever its Active is, and is no GuiButton or TextBox to it (measured, T2).
pub(crate) fn has_detector(cx: &Cx, id: InstanceId) -> bool {
    !cx.engine.options.edit_mode() && first_detector(cx, id).is_some()
}

fn first_detector(cx: &Cx, id: InstanceId) -> Option<InstanceId> {
    let class = cx.i.c.UIDragDetector?;
    let detectors: Vec<InstanceId> = {
        let state = cx.engine.state.borrow();
        let children = &state.dom.get(id)?.children;
        children.iter().copied().filter(|&child| state.dom.get(child).is_some_and(|instance| instance.class == class)).collect()
    };
    detectors.into_iter().find(|&detector| !cx.is_false(detector, cx.i.n.Enabled))
}

/// A box on the screen: its centre, size and rotation in logical px and degrees, and its unit (the UIScale it is under)
#[derive(Clone, Copy, Debug)]
struct Space {
    centre: (f64, f64),
    size: (f64, f64),
    rotation: f64,
    unit: f64,
}

impl Space {
    const NONE: Space = Space { centre: (0.0, 0.0), size: (0.0, 0.0), rotation: 0.0, unit: 1.0 };

    fn of(cx: &Cx, id: InstanceId) -> Option<Space> {
        cx.record(id, |r| {
            let (x, y) = crate::engine::layout::absolute_position(r);
            let unit = if r.scale != 0.0 { r.scale } else { 1.0 };
            Space { centre: (x + r.w / 2.0, y + r.h / 2.0), size: (r.w, r.h), rotation: r.rotation, unit }
        })
    }

    /// Its size in its own units, 1 where it has none
    fn local_size(&self) -> (f64, f64) {
        let side = |side: f64| if side > 0.0 { side / self.unit } else { 1.0 };
        (side(self.size.0), side(self.size.1))
    }

    /// A vector of the screen along its axes, in its units
    fn local(&self, vector: (f64, f64)) -> (f64, f64) {
        let (x, y) = turned(vector, -self.rotation);
        (x / self.unit, y / self.unit)
    }

    /// A vector along its axes, in its units, on the screen
    fn screen(&self, (x, y): (f64, f64)) -> (f64, f64) {
        turned((x * self.unit, y * self.unit), self.rotation)
    }
}

/// `vector` turned clockwise on the screen by `degrees`
fn turned((x, y): (f64, f64), degrees: f64) -> (f64, f64) {
    if degrees == 0.0 {
        return (x, y);
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

/// What a drag does to its object since it began: a translation on the screen (logical px) and a turn (degrees)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Motion {
    by: (f64, f64),
    turn: f64,
}

/// The functions scripts gave a UIDragDetector
#[derive(Default)]
pub(crate) struct Functions {
    style: Option<LuaFunction>,
    /// By priority, then in the order they were added
    constraints: Vec<(f64, ConnectionId, LuaFunction)>,
    /// What the constraints' connections belong to; nothing fires it
    signal: Option<SignalId>,
}

/// The parent of `id` and the instance its ancestors end in
fn home(cx: &Cx, id: InstanceId) -> (Option<InstanceId>, InstanceId) {
    let state = cx.engine.state.borrow();
    let parent = |id: InstanceId| state.dom.get(id).and_then(|instance| instance.parent);
    let mut top = id;
    while let Some(up) = parent(top) {
        top = up;
    }
    (parent(id), top)
}

fn draggable(cx: &Cx, id: InstanceId) -> bool {
    cx.is_true(id, cx.i.n.Draggable) && cx.is_true(id, cx.i.n.Active)
}

fn begin(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    let start = cx.get(id, cx.i.n.Position);
    let start_position = udim2_of(start.clone());
    cx.i.drag.borrow_mut().push(Active { target: id, detector: None, start_x: x, start_y: y, start_position, start_rotation: 0.0, start_box: Space::NONE, contained: false, home: home(cx, id), last: (x, y), origin: (0.0, 0.0) });
    cx.fire(id, cx.i.n.DragBegin, vec![start.unwrap_or(Value::Nil)]);
}

/// A left press that `id` gets: a Draggable object begins a drag (each one the press reaches does), but one that has a
/// UIDragDetector, which takes it (measured, T2).
pub(crate) fn press(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    if draggable(cx, id) && !has_detector(cx, id) {
        begin(cx, id, x, y);
    }
}

/// Where the canvas of the ScreenGui `id` lays out in starts on the screen (the input layer's points): its laid-out rect's
/// corner, (0, 0) for an object in no ScreenGui
fn canvas_origin(cx: &Cx, id: InstanceId) -> (f64, f64) {
    let root = cx.i.find_root(&cx.engine.state.borrow(), id);
    if !cx.is(root, cx.i.c.ScreenGui) {
        return (0.0, 0.0);
    }
    cx.record(root, |r| (r.x, r.y)).unwrap_or((0.0, 0.0))
}

/// A UIDragDetector's DragStart, DragContinue and DragEnd point, and the point its drag style function is given: the screen
/// point (x, y) from the corner of the canvas of the ScreenGui its object lays out in. Measured, Studio 0.748, a playing
/// client with Roblox's top bar (58), presses sent with UserInputService:CreateVirtualInput: in a ScreenGui that keeps the
/// bar's inset (IgnoreGuiInset false, CoreUISafeInsets) a press at screen (360, 318) is DragStart (360, 260), as its
/// InputObject.Position; in one that ignores it, (360, 202) is DragStart (360, 202), where InputObject.Position reads
/// (360, 144). The canvas's left edge is taken off alike, which no measurement has moved yet (TopbarSafeInsets, None past a
/// phone's cutout, a device's own safe area); the style function's point was not measured and is taken as the events' are.
fn at(active: &Active, x: f64, y: f64) -> Value {
    vector2(x - active.origin.0, y - active.origin.1)
}

/// The press's sink has a UIDragDetector: its drag begins. False without one
pub(crate) fn start(cx: &Cx, id: InstanceId, x: f64, y: f64) -> bool {
    let Some(detector) = first_detector(cx, id).filter(|_| !cx.engine.options.edit_mode()) else { return false };
    let start_position = udim2_of(cx.get(id, cx.i.n.Position));
    let start_rotation = cx.number(id, cx.i.n.Rotation).unwrap_or(0.0);
    let start_box = Space::of(cx, id).unwrap_or(Space::NONE);
    let active = Active { target: id, detector: Some(detector), start_x: x, start_y: y, start_position, start_rotation, start_box, contained: false, home: home(cx, id), last: (x, y), origin: canvas_origin(cx, id) };
    *cx.i.detecting.borrow_mut() = Some(active);
    cx.fire(detector, cx.i.n.DragStart, vec![at(&active, x, y)]);
    true
}

/// Whether a finger that comes down on `id` drags it
pub(crate) fn drags(cx: &Cx, id: InstanceId) -> bool {
    has_detector(cx, id) || draggable(cx, id)
}

/// A finger's drag of `id` ([`drags`]) begins
pub(crate) fn touch(cx: &Cx, id: InstanceId, x: f64, y: f64) {
    if !start(cx, id, x, y) {
        begin(cx, id, x, y);
    }
}

/// The Draggable objects that are dragged
pub(crate) fn dragged(cx: &Cx) -> Vec<InstanceId> {
    cx.i.drag.borrow().iter().map(|active| active.target).collect()
}

/// The object a UIDragDetector drags and the rank of its ScreenGui. None while that is off or not displayed: its drag then
/// hears no move, and not the release (measured, T2)
pub(crate) fn detected(cx: &Cx, ranks: &Ranks) -> Option<(InstanceId, usize)> {
    let target = cx.i.detecting.borrow().as_ref()?.target;
    let rank = ranks.of(cx, target)?;
    let root = cx.i.find_root(&cx.engine.state.borrow(), target);
    (!cx.is_false(root, cx.i.n.Enabled)).then_some((target, rank))
}

/// Ends a UIDragDetector's drag at (x, y) that cannot go on (measured, T2): the detector was disabled or left its object, the
/// object was hidden or given another parent, or left the DataModel with an ancestor. (A client fires DragEnd as it happens;
/// here it comes with the next frame or input. An ancestor hidden, or a property of the detector changed, ends nothing.)
pub(crate) fn settle(cx: &Cx, x: f64, y: f64) {
    let Some(active) = *cx.i.detecting.borrow() else { return };
    let n = &cx.i.n;
    let Some(detector) = active.detector.filter(|&detector| cx.alive(detector) && cx.alive(active.target)) else {
        *cx.i.detecting.borrow_mut() = None;
        return;
    };
    let kept = cx.engine.state.borrow().dom.get(detector).is_some_and(|instance| instance.parent == Some(active.target));
    if kept && !cx.is_false(detector, n.Enabled) && !cx.is_false(active.target, n.Visible) && home(cx, active.target) == active.home {
        return;
    }
    *cx.i.detecting.borrow_mut() = None;
    cx.fire(detector, n.DragEnd, vec![at(&active, x, y)]);
}

/// `motion` kept inside the BoundingUI's box: the object as a whole (BoundingBehavior EntireObject; an axis it is longer on is left
/// alone) or the point it was grabbed at (HitPoint). Automatic keeps the point until the whole object is inside.
fn bounded(cx: &Cx, active: &mut Active, detector: InstanceId, motion: Motion) -> Motion {
    let Some(Value::Instance(bounding)) = cx.get(detector, cx.i.n.BoundingUI) else { return motion };
    let Some(bounds) = Space::of(cx, bounding) else { return motion };
    let start = active.start_box;
    let (sin, cos) = (start.rotation + motion.turn - bounds.rotation).to_radians().sin_cos();
    let (w, h) = start.size;
    let half = ((w * cos.abs() + h * sin.abs()) / 2.0, (w * sin.abs() + h * cos.abs()) / 2.0);
    let room = (bounds.size.0 / 2.0, bounds.size.1 / 2.0);
    // (along the bounds' axes, from their centre)
    let placed = |point: (f64, f64), by: (f64, f64)| turned((point.0 + by.0 - bounds.centre.0, point.1 + by.1 - bounds.centre.1), -bounds.rotation);
    let inside = |by: (f64, f64)| {
        const SLACK: f64 = 0.01;
        let (x, y) = placed(start.centre, by);
        x.abs() + half.0 <= room.0 + SLACK && y.abs() + half.1 <= room.1 + SLACK
    };
    active.contained = active.contained || inside((0.0, 0.0));
    let whole = match cx.enum_name(detector, cx.i.n.BoundingBehavior).as_str() {
        "EntireObject" => true,
        "HitPoint" => false,
        _ => active.contained,
    };
    let (point, margin) = if whole { (start.centre, half) } else { ((active.start_x, active.start_y), (0.0, 0.0)) };
    let (x, y) = placed(point, motion.by);
    let keep = |at: f64, room: f64, margin: f64| if margin <= room { clamp(at, margin - room, room - margin) } else { at };
    let kept = (keep(x, room.0, margin.0), keep(y, room.1, margin.1));
    let by = if kept == (x, y) {
        motion.by
    } else {
        let (kx, ky) = turned(kept, bounds.rotation);
        (kx + bounds.centre.0 - point.0, ky + bounds.centre.1 - point.1)
    };
    active.contained = active.contained || inside(by);
    Motion { by, ..motion }
}

fn set_position(cx: &Cx, id: InstanceId, scale_x: f64, offset_x: f64, scale_y: f64, offset_y: f64) -> LuaResult<()> {
    let value = cx.datatype("UDim2", "new", (scale_x, offset_x, scale_y, offset_y))?;
    cx.assign(id, "Position", value)
}

/// A move of the Draggable object `id`: it meets the pointer where it lies now (`retake_drawn`)
pub(crate) fn move_to(cx: &Cx, id: InstanceId, x: f64, y: f64) -> LuaResult<()> {
    let Some(active) = cx.i.drag.borrow().iter().find(|active| active.target == id).copied().filter(|_| cx.alive(id)) else { return Ok(()) };
    let start = active.start_position;
    let (dx, dy) = (x - active.start_x, y - active.start_y);
    set_position(cx, active.target, start.x.scale as f64, start.x.offset as f64 + dx, start.y.scale as f64, start.y.offset as f64 + dy)?;
    cx.i.retake_drawn(cx.engine);
    Ok(())
}

/// A move of the UIDragDetector's drag ([`settle`] first): its object meets the pointer where it lies now (`retake_drawn`)
pub(crate) fn detect(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let result = detect_move(cx, x, y);
    cx.i.retake_drawn(cx.engine);
    result
}

/// The boxes a drag is measured in: the object's container, its LayerCollector and the ReferenceUIInstance
struct Spaces {
    container: Space,
    layer: Space,
    reference: Option<Space>,
}

impl Spaces {
    fn of(cx: &Cx, target: InstanceId, detector: InstanceId) -> Spaces {
        let (parent, root) = {
            let state = cx.engine.state.borrow();
            (state.dom.get(target).and_then(|i| i.parent), cx.i.find_root(&state, target))
        };
        let reference = match cx.get(detector, cx.i.n.ReferenceUIInstance) {
            Some(Value::Instance(reference)) => Space::of(cx, reference),
            _ => None,
        };
        Spaces { container: parent.and_then(|p| Space::of(cx, p)).unwrap_or(Space::NONE), layer: Space::of(cx, root).unwrap_or(Space::NONE), reference }
    }

    /// The space of a UIDragDetectorDragSpace item: its box, and its origin where that is not the container's (Position's own).
    /// Reference without a ReferenceUIInstance is Parent.
    fn named(&self, name: &str) -> (Space, Option<(f64, f64)>) {
        match (name, self.reference) {
            ("LayerCollector", _) => {
                let layer = self.layer;
                (layer, Some((layer.centre.0 - layer.size.0 / 2.0, layer.centre.1 - layer.size.1 / 2.0)))
            }
            ("Reference", Some(reference)) => (reference, Some(reference.centre)),
            _ => (self.container, None),
        }
    }
}

/// The motion the detector's DragStyle proposes for the pointer at (x, y). None: the object stays where it is
fn proposed(cx: &Cx, active: &Active, detector: InstanceId, spaces: &Spaces, x: f64, y: f64) -> LuaResult<Option<Motion>> {
    let n = &cx.i.n;
    let (dx, dy) = (x - active.start_x, y - active.start_y);
    let style = cx.enum_name(detector, n.DragStyle);
    Ok(match style.as_str() {
        "TranslatePlane" => Some(Motion { by: (dx, dy), turn: 0.0 }),
        "TranslateLine" => {
            let axis = match cx.get(detector, n.DragAxis) {
                Some(Value::Vector2(v)) => (v.x as f64, v.y as f64),
                _ => (1.0, 0.0),
            };
            let (ax, ay) = turned(axis, spaces.reference.unwrap_or(spaces.container).rotation);
            let length = (ax * ax + ay * ay).sqrt();
            let mut by = (dx, dy);
            if length > 0.0 {
                let along = (dx * ax + dy * ay) / length;
                by = (ax / length * along, ay / length * along);
            }
            Some(Motion { by, turn: 0.0 })
        }
        "Rotate" => {
            // Measured: pressed 40 px right of the centre and moved to 40 px below it, Rotation and DragRotation read 90
            // (clockwise on screen)
            let own = active.start_box.centre;
            let about = spaces.reference.map_or(own, |reference| reference.centre);
            let swept = (y - about.1).atan2(x - about.0) - (active.start_y - about.1).atan2(active.start_x - about.0);
            let mut angle = swept.to_degrees();
            while angle > 180.0 {
                angle -= 360.0;
            }
            while angle <= -180.0 {
                angle += 360.0;
            }
            let turn = angle_limited(cx, detector, angle);
            // (about the reference's centre the object goes round it; about its own it stays)
            let arm = (own.0 - about.0, own.1 - about.1);
            let end = turned(arm, turn);
            Some(Motion { by: (end.0 - arm.0, end.1 - arm.1), turn })
        }
        _ => {
            let Some(function) = cx.i.drag_functions.borrow().get(&detector).and_then(|f| f.style.clone()) else { return Ok(None) };
            let place = cx.to_lua(&at(active, x, y))?;
            called(cx, &function, LuaMultiValue::from_iter([place]))?.and_then(|results| returned(cx, active, detector, spaces, &results, Motion::default()))
        }
    })
}

/// `angle` in the range of MinDragAngle and MaxDragAngle, where the maximum is greater
fn angle_limited(cx: &Cx, detector: InstanceId, angle: f64) -> f64 {
    let (min, max) = (cx.number(detector, cx.i.n.MinDragAngle).unwrap_or(0.0), cx.number(detector, cx.i.n.MaxDragAngle).unwrap_or(0.0));
    if max > min { clamp(angle, min, max) } else { angle }
}

/// `motion` in the range of MinDragTranslation and MaxDragTranslation, on each axis whose maximum is greater (a Scale is of the
/// object's container)
fn limited(cx: &Cx, detector: InstanceId, container: &Space, motion: Motion) -> Motion {
    let limit = |name| cx.get(detector, name).and_then(|v| v.as_udim2());
    let (Some(min), Some(max)) = (limit(cx.i.n.MinDragTranslation), limit(cx.i.n.MaxDragTranslation)) else { return motion };
    let (low, high) = (resolved(&min, container), resolved(&max, container));
    if high.0 <= low.0 && high.1 <= low.1 {
        return motion;
    }
    let (mut x, mut y) = container.local(motion.by);
    if high.0 > low.0 {
        x = clamp(x, low.0, high.0);
    }
    if high.1 > low.1 {
        y = clamp(y, low.1, high.1);
    }
    Motion { by: container.screen((x, y)), ..motion }
}

/// A UDim2's length along the axes of `space`, in its units
fn resolved(value: &dom::UDim2, space: &Space) -> (f64, f64) {
    let (w, h) = space.local_size();
    (value.x.scale as f64 * w + value.x.offset as f64, value.y.scale as f64 * h + value.y.offset as f64)
}

/// Where the object's anchor point was when the drag began
fn anchor(cx: &Cx, active: &Active) -> (f64, f64) {
    let (ax, ay) = cx.vector2(active.target, cx.i.n.AnchorPoint);
    let start = active.start_box;
    let arm = turned(((ax - 0.5) * start.size.0, (ay - 0.5) * start.size.1), start.rotation);
    (start.centre.0 + arm.0, start.centre.1 + arm.1)
}

/// `motion` as a constraint function gets it: a UDim2 (in Scale with a Scale ResponseStyle, else in Offset) and a rotation, in the
/// detector's DragSpace and DragRelativity
fn given(cx: &Cx, active: &Active, detector: InstanceId, spaces: &Spaces, motion: Motion) -> LuaResult<LuaMultiValue> {
    let n = &cx.i.n;
    let (space, origin) = spaces.named(&cx.enum_name(detector, n.DragSpace));
    let in_scale = matches!(cx.enum_name(detector, n.ResponseStyle).as_str(), "Scale" | "CustomScale");
    let (w, h) = space.local_size();
    // (a place or length of the space in the response's unit)
    let unit = |(x, y): (f64, f64)| if in_scale { ((x / w, y / h), (0.0, 0.0)) } else { ((0.0, 0.0), (x, y)) };
    let (mut scale, mut offset) = unit(space.local(motion.by));
    let mut turn = motion.turn;
    if cx.enum_name(detector, n.DragRelativity) != "Relative" {
        let (from_scale, from_offset, from_turn) = match origin {
            None => {
                let start = active.start_position;
                ((start.x.scale as f64, start.y.scale as f64), (start.x.offset as f64, start.y.offset as f64), active.start_rotation)
            }
            Some(origin) => {
                let at = anchor(cx, active);
                let (scale, offset) = unit(space.local((at.0 - origin.0, at.1 - origin.1)));
                (scale, offset, active.start_box.rotation - space.rotation)
            }
        };
        scale = (scale.0 + from_scale.0, scale.1 + from_scale.1);
        offset = (offset.0 + from_offset.0, offset.1 + from_offset.1);
        turn += from_turn;
    }
    let place = cx.datatype("UDim2", "new", (scale.0, offset.0, scale.1, offset.1))?;
    Ok(LuaMultiValue::from_iter([place, LuaValue::Number(turn)]))
}

/// The motion a function's results ask for: a UDim2, a rotation (left out: that of `before`), then the
/// UIDragDetectorDragRelativity and UIDragDetectorDragSpace they are in (left out: the detector's). None without a UDim2
fn returned(cx: &Cx, active: &Active, detector: InstanceId, spaces: &Spaces, results: &LuaMultiValue, before: Motion) -> Option<Motion> {
    let n = &cx.i.n;
    let at = |index: usize| results.get(index).map_or(Value::Nil, convert::from_lua);
    let place = at(0).as_udim2()?;
    let item = |index: usize, name| match at(index) {
        Value::EnumItem(item) => cx.engine.reflection.enum_item_info(item).name.to_string(),
        _ => cx.enum_name(detector, name),
    };
    let relative = item(2, n.DragRelativity) == "Relative";
    let (space, origin) = spaces.named(&item(3, n.DragSpace));
    let (x, y) = resolved(&place, &space);
    let turn = at(1).as_number();
    if relative {
        return Some(Motion { by: space.screen((x, y)), turn: turn.unwrap_or(before.turn) });
    }
    Some(match origin {
        None => {
            let start = resolved(&active.start_position, &space);
            Motion { by: space.screen((x - start.0, y - start.1)), turn: turn.map_or(before.turn, |turn| turn - active.start_rotation) }
        }
        Some(origin) => {
            let (from, to) = (anchor(cx, active), space.screen((x, y)));
            Motion {
                by: (to.0 + origin.0 - from.0, to.1 + origin.1 - from.1),
                turn: turn.map_or(before.turn, |turn| turn + space.rotation - active.start_box.rotation),
            }
        }
    })
}

/// Runs a script's function to its end: its results, or None when it failed (the output gets its error) or waits
fn called(cx: &Cx, function: &LuaFunction, args: LuaMultiValue) -> LuaResult<Option<LuaMultiValue>> {
    let call = globals::call_then(cx.lua, cx.engine, function.clone(), args, || false)?;
    Ok(match call.outcome()? {
        globals::CallOutcome::Finished(results) => Some(results),
        globals::CallOutcome::Failed(message, trace) => {
            cx.engine.output("error", message, trace);
            None
        }
        globals::CallOutcome::Pending => None,
    })
}

fn detect_move(cx: &Cx, x: f64, y: f64) -> LuaResult<()> {
    let Some(mut active) = *cx.i.detecting.borrow() else { return Ok(()) };
    // (a move to where the mouse is drags nothing: measured, T2)
    let Some(detector) = active.detector.filter(|_| active.last != (x, y)) else { return Ok(()) };
    active.last = (x, y);
    *cx.i.detecting.borrow_mut() = Some(active);
    let n = &cx.i.n;
    let spaces = Spaces::of(cx, active.target, detector);
    let Some(mut motion) = proposed(cx, &active, detector, &spaces, x, y)? else {
        cx.fire(detector, n.DragContinue, vec![at(&active, x, y)]);
        return Ok(());
    };

    // The constraint functions, from the least priority to the greatest, each given what the one before it answered
    let constraints: Vec<LuaFunction> = {
        let state = cx.engine.state.borrow();
        let functions = cx.i.drag_functions.borrow();
        let added = functions.get(&detector).map(|f| f.constraints.as_slice()).unwrap_or_default();
        added.iter().filter(|(_, connection, _)| state.signals.is_connected(*connection)).map(|(_, _, function)| function.clone()).collect()
    };
    for function in constraints {
        let args = given(cx, &active, detector, &spaces, motion)?;
        if let Some(results) = called(cx, &function, args)? {
            motion = returned(cx, &active, detector, &spaces, &results, motion).unwrap_or(motion);
        }
    }
    // (a function may have ended the drag)
    if cx.i.detecting.borrow().is_none() || !cx.alive(active.target) || !cx.alive(detector) {
        return Ok(());
    }

    let rotates = cx.enum_name(detector, n.DragStyle) == "Rotate";
    motion.turn = angle_limited(cx, detector, motion.turn);
    if !rotates {
        motion = limited(cx, detector, &spaces.container, motion);
        motion = bounded(cx, &mut active, detector, motion);
        *cx.i.detecting.borrow_mut() = Some(active);
    }

    let container = spaces.container;
    let (w, h) = container.local_size();
    let (dx, dy) = container.local(motion.by);
    let response = cx.enum_name(detector, n.ResponseStyle);
    let in_scale = response == "Scale" || response == "CustomScale";
    // (DragUDim2 is along the reference's axes when there is one)
    let along = spaces.reference.map_or((dx, dy), |reference| Space { unit: container.unit, ..reference }.local(motion.by));
    let translation = if in_scale {
        cx.datatype("UDim2", "fromScale", (along.0 / w, along.1 / h))?
    } else {
        cx.datatype("UDim2", "fromOffset", along)?
    };
    cx.set(detector, n.DragUDim2, convert::from_lua(&translation));
    let turns = rotates || motion.turn != 0.0;
    if turns {
        cx.set(detector, n.DragRotation, Value::Number(motion.turn));
    }
    if response == "Offset" || response == "Scale" {
        let start = active.start_position;
        let (scale, offset) = ((start.x.scale as f64, start.y.scale as f64), (start.x.offset as f64, start.y.offset as f64));
        if turns || cx.number(active.target, n.Rotation).unwrap_or(0.0) != active.start_rotation {
            cx.assign(active.target, "Rotation", LuaValue::Number(active.start_rotation + motion.turn))?;
        }
        if rotates && spaces.reference.is_none() && motion.by == (0.0, 0.0) {
            // (turned about its own centre: its Position stays what it is)
        } else if in_scale {
            set_position(cx, active.target, scale.0 + dx / w, offset.0, scale.1 + dy / h, offset.1)?;
        } else {
            set_position(cx, active.target, scale.0, offset.0 + dx, scale.1, offset.1 + dy)?;
        }
    }
    cx.fire(detector, n.DragContinue, vec![at(&active, x, y)]);
    Ok(())
}

/// The Draggable objects' drags end, the bottommost first (measured, T2). Returns what they were
pub(crate) fn release(cx: &Cx, x: f64, y: f64) -> Vec<InstanceId> {
    let drags = std::mem::take(&mut *cx.i.drag.borrow_mut());
    for active in drags.iter().rev().filter(|active| cx.alive(active.target)) {
        cx.fire(active.target, cx.i.n.DragStopped, vec![Value::Number(x), Value::Number(y)]);
    }
    drags.into_iter().map(|active| active.target).collect()
}

/// The UIDragDetector's drag ends: with DragEnd if it hears the release ([`detected`])
pub(crate) fn release_detected(cx: &Cx, heard: bool, x: f64, y: f64) {
    let detected = cx.i.detecting.borrow_mut().take();
    cx.i.drag_dropped.set(detected.is_some());
    if let Some((active, detector)) = detected.and_then(|active| Some((active, active.detector?))).filter(|_| heard) {
        cx.fire(detector, cx.i.n.DragEnd, vec![at(&active, x, y)]);
    }
}

/// The object a detector drags, its parent
fn target_of(engine: &Engine, detector: InstanceId) -> Option<InstanceId> {
    engine.state.borrow().dom.get(detector)?.parent
}

/// The object a write of DragUDim2 or DragRotation moves: the detector's, while it is not dragged and its ResponseStyle moves it
fn written(cx: &Cx, detector: InstanceId) -> Option<InstanceId> {
    let dragging = cx.i.detecting.borrow().is_some_and(|active| active.detector == Some(detector));
    let responds = matches!(cx.enum_name(detector, cx.i.n.ResponseStyle).as_str(), "Offset" | "Scale");
    target_of(cx.engine, detector).filter(|&target| !dragging && responds && cx.is(target, cx.i.c.GuiObject))
}

/// UIDragDetector's methods, and its properties a write acts on
pub(crate) fn install(behaviors: &mut Behaviors, class: ClassId, input: &Rc<Input>) {
    let n = &input.n;
    let i = input.clone();
    behaviors.add_method(class, n.SetDragStyleFunction, method(move |_, _, id, args| {
        let function = match args.get(1) {
            LuaValue::Function(function) => Some(function.clone()),
            _ => None,
        };
        i.drag_functions.borrow_mut().entry(id).or_default().style = function;
        Ok(none())
    }));
    let i = input.clone();
    behaviors.add_method(class, n.AddConstraintFunction, method(move |lua, engine, id, args| {
        let priority = args.number(1).unwrap_or(0.0);
        let LuaValue::Function(function) = args.get(2) else { return raise("Argument 2 missing or nil") };
        let signal = i.drag_functions.borrow().get(&id).and_then(|f| f.signal);
        let signal = signal.unwrap_or_else(|| types::new_signal(engine, "AddConstraintFunction"));
        let mut functions = i.drag_functions.borrow_mut();
        let functions = functions.entry(id).or_default();
        functions.signal = Some(signal);
        let connection = {
            let mut state = engine.state.borrow_mut();
            functions.constraints.retain(|(_, connection, _)| state.signals.is_connected(*connection));
            state.signals.connect_with(signal, function.clone(), false, false)
        };
        let at = functions.constraints.partition_point(|&(other, ..)| other <= priority);
        functions.constraints.insert(at, (priority, connection, function.clone()));
        Ok(values([LuaValue::UserData(lua.create_any_userdata(types::LConnection(connection))?)]))
    }));
    // DragUDim2 and DragRotation written while nothing is dragged move and turn the object by what changes
    let i = input.clone();
    let setter: SetterFn = Rc::new(move |lua, engine, id, value| {
        let cx = Cx { lua, engine, i: &i };
        let Some(to) = convert::from_lua(&value).as_udim2() else {
            return raise(format!("Unable to assign property DragUDim2. UDim2 expected, got {}", value.type_name()));
        };
        let from = udim2_of(cx.get(id, i.n.DragUDim2));
        cx.set(id, i.n.DragUDim2, Value::UDim2(to));
        if let Some(target) = written(&cx, id) {
            let at = udim2_of(cx.get(target, i.n.Position));
            let sum = |at: dom::UDim, to: dom::UDim, from: dom::UDim| {
                (at.scale as f64 + to.scale as f64 - from.scale as f64, at.offset as f64 + to.offset as f64 - from.offset as f64)
            };
            let (x, y) = (sum(at.x, to.x, from.x), sum(at.y, to.y, from.y));
            set_position(&cx, target, x.0, x.1, y.0, y.1).map_err(Flow::Fail)?;
        }
        Ok(())
    });
    behaviors.add_setter(class, n.DragUDim2, setter);
    let i = input.clone();
    let setter: SetterFn = Rc::new(move |lua, engine, id, value| {
        let cx = Cx { lua, engine, i: &i };
        let Some(to) = convert::from_lua(&value).as_number() else {
            return raise(format!("Unable to assign property DragRotation. float expected, got {}", value.type_name()));
        };
        let from = cx.number(id, i.n.DragRotation).unwrap_or(0.0);
        cx.set(id, i.n.DragRotation, Value::Number(to));
        if let Some(target) = written(&cx, id) {
            let at = cx.number(target, i.n.Rotation).unwrap_or(0.0);
            cx.assign(target, "Rotation", LuaValue::Number(at + to - from)).map_err(Flow::Fail)?;
        }
        Ok(())
    });
    behaviors.add_setter(class, n.DragRotation, setter);

    // The selection mode's speeds: a value below 0 is clamped to 0
    let i = input.clone();
    let setter: SetterFn = Rc::new(move |lua, engine, id, value| {
        let cx = Cx { lua, engine, i: &i };
        let Some(speed) = convert::from_lua(&value).as_udim2() else {
            return raise(format!("Unable to assign property SelectionModeDragSpeed. UDim2 expected, got {}", value.type_name()));
        };
        let positive = |speed: dom::UDim| dom::UDim::new(speed.scale.max(0.0), speed.offset.max(0));
        cx.set(id, i.n.SelectionModeDragSpeed, Value::UDim2(dom::UDim2::new(positive(speed.x), positive(speed.y))));
        Ok(())
    });
    behaviors.add_setter(class, n.SelectionModeDragSpeed, setter);
    let i = input.clone();
    let setter: SetterFn = Rc::new(move |lua, engine, id, value| {
        let cx = Cx { lua, engine, i: &i };
        let Some(speed) = convert::from_lua(&value).as_number() else {
            return raise(format!("Unable to assign property SelectionModeRotateSpeed. float expected, got {}", value.type_name()));
        };
        cx.set(id, i.n.SelectionModeRotateSpeed, Value::Number(speed.max(0.0)));
        Ok(())
    });
    behaviors.add_setter(class, n.SelectionModeRotateSpeed, setter);
}
