//! Input tests: ports of runtime/tests/hit.luau, scroll_physics.luau (Studio's measured wheel
//! traces), presentation.luau and native_clipboard.luau, plus TextBox and drag checks of the
//! measured rules in runtime/input/textbox.luau and drag.luau. The scripts run in the Rust engine
//! with test hooks as globals (the Luau tests' direct module calls):
//!   Dispatch(event)  Input.Dispatch        Flush()  Scheduler.FlushDeferred
//!   UpdateAll()      Layout.UpdateAll      Step(dt) Scrolling.Step
//!   StepDisplay(dt)  Scheduler.StepDisplayDuration
//!   Order()          Hit.DrawOrder names   Contains(index, x, y)  Hit.Contains
//!   HitAt(x, y)      Hit.At                Interactable(object)   Hit.Interactable
//!   Enable(on)       Input.EnablePresentation   Apply(packet, phase)  Input.ApplyPresentation
//!   Snapshot()       Input.PresentationSnapshot  Route(list, notches, taker?)  Scrolling.Route
//!   Stop(object)     Scrolling.Stop        Serial(object)  the creation id

use std::rc::Rc;

use mlua::prelude::*;
use serde_json::{Value as Json, json};

use super::{Cx, hit, scrolling};
use crate::engine::{
    Engine, InstanceId,
    lua::{self as engine_lua, globals::CallOutcome, instance_value},
    scheduler,
    session::Session,
};

fn start(width: f64, height: f64) -> (Lua, Rc<Engine>) {
    let mut options = crate::engine::options();
    options.profile.device.viewport = Some((width, height));
    let engine = crate::engine::new_engine(options).expect("engine");
    let lua = Lua::new();
    crate::engine::start_for_test(&lua, &engine).expect("start");
    engine.state.borrow_mut().sched.set_main_thread(&lua.current_thread());
    (lua, engine)
}

fn id_of(value: &LuaValue) -> LuaResult<InstanceId> {
    engine_lua::instance_id(value).ok_or_else(|| LuaError::runtime("instance expected"))
}

fn json_of(lua: &Lua, value: LuaValue) -> LuaResult<Json> {
    lua.from_value(value)
}

fn to_lua(lua: &Lua, value: &Json) -> LuaResult<LuaValue> {
    let options = LuaSerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false).set_array_metatable(false);
    lua.to_value_with(value, options)
}

/// The test hooks as globals of a script environment.
fn hooks(lua: &Lua, engine: &Rc<Engine>, env: &LuaTable) -> LuaResult<()> {
    let input = super::get(engine).unwrap();
    macro_rules! hook {
        ($e:ident, $i:ident, $name:expr, |$lua:ident, $args:tt: $ty:ty| $body:expr) => {{
            let $e = $e.clone();
            let $i = $i.clone();
            let f = lua.create_function(move |$lua, $args: $ty| {
                let ($e, $i) = (&$e, &$i);
                let _ = ($e, $i);
                $body
            })?;
            env.raw_set($name, f)?;
        }};
    }
    hook!(engine, input, "Dispatch", |lua, event: LuaValue| input.dispatch(lua, engine, &json_of(lua, event)?));
    hook!(engine, input, "Flush", |lua, _a: ()| scheduler::flush_deferred(lua, engine));
    // (the frame's input step alone: the mouse's move and the gamepad's input a frame takes there)
    hook!(engine, input, "TakeInput", |lua, _a: ()| input.take_movement(lua, engine));
    hook!(engine, input, "UpdateAll", |_lua, _a: ()| {
        crate::engine::layout::update_all(engine);
        Ok(())
    });
    hook!(engine, input, "Step", |lua, dt: f64| scrolling::step(&Cx { lua, engine, i: input }, dt));
    hook!(engine, input, "StepDisplay", |lua, dt: f64| scheduler::step_display_duration(lua, engine, dt).map(|_| ()));
    hook!(engine, input, "Order", |lua, _a: ()| {
        let order = input.draw_order(engine);
        let names = lua.create_table()?;
        for entry in order.iter() {
            names.raw_push(engine.state.borrow().dom.at(entry.id).name.to_string())?;
        }
        Ok(names)
    });
    hook!(engine, input, "Contains", |_lua, (index, x, y): (usize, f64, f64)| {
        let order = input.draw_order(engine);
        Ok(hit::contains(&order[index - 1], x, y))
    });
    hook!(engine, input, "HitAt", |lua, (x, y): (f64, f64)| {
        let list = lua.create_table()?;
        for id in input.hit_at(engine, x, y) {
            list.raw_push(instance_value(lua, engine, id)?)?;
        }
        Ok(list)
    });
    hook!(engine, input, "Interactable", |_lua, object: LuaValue| Ok(input.interactable(&engine.state.borrow(), id_of(&object)?)));
    hook!(engine, input, "Enable", |_lua, on: bool| {
        input.enable_presentation(engine, on);
        Ok(())
    });
    hook!(engine, input, "Apply", |lua, (packet, phase): (LuaValue, Option<String>)| {
        input.apply_presentation(lua, engine, &json_of(lua, packet)?, phase.as_deref().unwrap_or(""))
    });
    hook!(engine, input, "Snapshot", |lua, _a: ()| match input.presentation_snapshot(lua, engine) {
        Some(snapshot) => to_lua(lua, &snapshot),
        None => Ok(LuaValue::Nil),
    });
    hook!(engine, input, "Route", |lua, (list, notches, taker, shift): (LuaTable, f64, Option<f64>, Option<bool>)| {
        let mut ids = Vec::new();
        for value in list.sequence_values::<LuaValue>() {
            ids.push(id_of(&value?)?);
        }
        let taker = taker.map(|t| json!(t));
        let (taken, ..) = scrolling::route(&Cx { lua, engine, i: input }, &ids, notches, shift.unwrap_or(false), taker.as_ref());
        match taken {
            Some(id) => instance_value(lua, engine, id),
            None => Ok(LuaValue::Nil),
        }
    });
    hook!(engine, input, "Stop", |lua, object: LuaValue| {
        scrolling::stop(&Cx { lua, engine, i: input }, id_of(&object)?);
        Ok(())
    });
    hook!(engine, input, "Serial", |_lua, object: LuaValue| Ok(engine.state.borrow().dom.at(id_of(&object)?).serial));
    hook!(engine, input, "TakeClipboard", |lua, _a: ()| match input.take_clipboard() {
        Some(bytes) => Ok(LuaValue::String(lua.create_string(&bytes)?)),
        None => Ok(LuaValue::Nil),
    });
    Ok(())
}

/// Runs `source` with the test hooks; panics with the script's error.
pub(super) fn run(lua: &Lua, engine: &Rc<Engine>, source: &str) {
    run_with(lua, engine, source, &|_, _| Ok(()));
}

/// [`run`] with more globals: `extra` adds them to the script's environment after the test hooks.
pub(super) fn run_with(lua: &Lua, engine: &Rc<Engine>, source: &str, extra: &dyn Fn(&Lua, &LuaTable) -> LuaResult<()>) {
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(lua, engine, script).expect("environment");
    hooks(lua, engine, &env).expect("hooks");
    extra(lua, &env).expect("extra globals");
    let function = lua.load(source).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(lua, engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("test script failed: {message}");
    }
}

/// runtime/tests/hit.luau (without the profile counters of the Luau same-point cache, and without
/// toggling rotation clipping, an engine option here)
#[test]
fn hit_order_geometry_and_interactability() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Game = game
local function Make(Class, Name, Parent, Z)
	local Object = Instance.new(Class)
	Object.Name = Name
	if Object:IsA("GuiObject") then
		Object.Size = UDim2.fromOffset(100, 100)
		Object.ZIndex = Z or 1
	end
	Object.Parent = Parent
	return Object
end
local Root = Make("ScreenGui", "Root", Game:GetService("CoreGui"))
Root.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
local A = Make("Frame", "A", Root, 2)
local B = Make("Frame", "B", Root, 1)
local C = Make("Frame", "C", A, 1)
local Folder = Make("Folder", "Folder", Root)
local E = Make("Frame", "E", Folder, 2)
local function Check(Expected)
	UpdateAll()
	local Names = table.concat(Order(), ",")
	assert(Names == Expected, Names .. " ~= " .. Expected)
end
Check("B,A,C,E")
A.Position = UDim2.fromOffset(40, 40)
Check("B,A,C,E")
assert(HitAt(45, 45)[1] == E)
B.ZIndex = 3
Check("A,C,E,B")
C.Parent = B
Check("A,E,B,C")
A.Visible = false
Check("E,B,C")
A.Visible = true
Check("A,E,B,C")
Root.Enabled = false
Check("")
Root.Enabled = true
Root.ZIndexBehavior = Enum.ZIndexBehavior.Global
Check("C,A,E,B")
local Group = Make("CanvasGroup", "Group", Root, 1)
local High = Make("Frame", "High", Group, 10)
Check("C,Group,High,A,E,B")
Root.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
Check("Group,High,A,E,B,C")
Group:Destroy()
Check("A,E,B,C")
B.Interactable = false
assert(not Interactable(C))
B.Interactable = true
B.Active = false
assert(Interactable(C))
B.ClipsDescendants = true
C.Position = UDim2.fromOffset(80, 0)
Check("A,E,B,C")
assert(Contains(4, 100, 50) and not Contains(4, 101, 50))
B.Rotation = 90
Check("A,E,B,C")
assert(Contains(4, 50, 150), "rotation maps point and disables subtree clipping")
E.Parent = B
Check("A,B,C,E")
local Overlay = Make("ScreenGui", "Overlay", Game:GetService("CoreGui"))
Overlay.DisplayOrder = 10
local Top = Make("Frame", "Top", Overlay)
Check("A,B,C,E,Top")
Overlay.DisplayOrder = -10
Check("Top,A,B,C,E")
Overlay:Destroy()
local Scroll = Make("ScrollingFrame", "Scroll", Root, 4)
Scroll.CanvasSize = UDim2.fromOffset(100, 500)
local Cell = Make("Frame", "Cell", Scroll)
Cell.Position = UDim2.fromOffset(0, 150)
Check("A,B,C,E,Scroll,Cell")
assert(not Contains(6, 50, 175))
Scroll.CanvasPosition = Vector2.new(0, 150)
Check("A,B,C,E,Scroll,Cell")
assert(Contains(6, 50, 50))
Cell.Size = UDim2.fromOffset(20, 20)
Check("A,B,C,E,Scroll,Cell")
assert(not Contains(6, 50, 50))
B.Interactable = false
local Blocked = HitAt(50, 50)
assert(not table.find(Blocked, B) and not table.find(Blocked, E))
B.Interactable = true
assert(table.find(HitAt(50, 50), B))
assert(#HitAt(700, 500) == 0, "point changes must miss")
HitAt(50, 50)
B.Position = UDim2.fromOffset(600, 0)
UpdateAll()
assert(not table.find(HitAt(50, 50), B), "geometry changes must invalidate")
for _, Mutate in {
	function() A.Rotation = 45 end,
	function() C.Parent = A end,
	function() A.Visible = false end,
	function() A.Visible = true end,
	function() Root.Enabled = false end,
	function() Root.Enabled = true end,
} do
	local Before = HitAt(50, 50)
	Mutate()
	UpdateAll()
	local After = HitAt(50, 50)
	assert(typeof(Before) == "table" and typeof(After) == "table")
end
-- GetGuiObjectsAtPosition: every GuiObject at the point (also non-interactable), topmost first
B.Position = UDim2.fromOffset(0, 0)
B.Interactable = false
local Names = {}
for _, Object in game:GetService("CoreGui"):GetGuiObjectsAtPosition(50, 50) do
	table.insert(Names, Object.Name)
end
assert(table.find(Names, "B"), table.concat(Names, ","))
assert(B.GuiState == Enum.GuiState.NonInteractable and E.GuiState == Enum.GuiState.NonInteractable)
"#,
    );
}

/// runtime/tests/scroll_physics.luau: Studio's measured wheel traces (float32 spring), frame by frame.
#[test]
fn scroll_physics_matches_studio_traces() {
    let path = crate::engine::default_repo().join("tools/interaction/reference/scroll-physics.json");
    let text = std::fs::read_to_string(path).expect("reference");
    let reference = crate::engine::lune_json::decode(&text).expect("json");
    let (lua, engine) = start(1600.0, 1000.0);
    let cases = to_lua(&lua, &reference["cases"]).unwrap();
    lua.globals().set("Cases", cases).unwrap();
    let cases = lua.globals().get::<LuaValue>("Cases").unwrap();
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).unwrap();
    hooks(&lua, &engine, &env).unwrap();
    env.raw_set("Cases", cases).unwrap();
    let source = r#"
local Samples, Exact = 0, 0
for _, Case in Cases do
	local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
	Root.IgnoreGuiInset = true
	local Scroll = Instance.new("ScrollingFrame", Root)
	local Scale = Case.scale or 1
	Scroll.Size = UDim2.fromOffset(Case.window[1] / Scale, Case.window[2] / Scale)
	Scroll.CanvasSize = UDim2.fromOffset(Case.canvas[1] / Scale, Case.canvas[2] / Scale)
	Instance.new("UIScale", Scroll).Scale = Scale
	Scroll.BorderSizePixel = 0
	Scroll.ScrollBarThickness = 0
	Scroll.ScrollingDirection = Enum.ScrollingDirection.Y
	if Case.elastic then Scroll.ElasticBehavior = Enum.ElasticBehavior[Case.elastic] end
	if Case.listener then Scroll:GetPropertyChangedSignal("CanvasPosition"):Connect(function() end) end
	UpdateAll()
	assert(Scroll.AbsoluteWindowSize == Vector2.new(Case.window[1], Case.window[2])
		and Scroll.AbsoluteCanvasSize == Vector2.new(Case.canvas[1], Case.canvas[2]), Case.name .. ": scaled geometry differs")
	Scroll.CanvasPosition = Vector2.new(Case.samples[1].x, Case.samples[1].y)
	for Frame, Sample in Case.samples do
		Step(Sample.dt)
		UpdateAll()
		local Position, Velocity = Scroll.CanvasPosition, Scroll:GetScrollVelocity()
		local Expected = Vector2.new(Sample.x, Sample.y)
		assert(Position == Expected,
			string.format("%s frame %d: position %.9f, expected %.9f", Case.name, Frame, Position.Y, Expected.Y))
		assert(Velocity.X == Sample.vx and Velocity.Y == Sample.vy, Case.name .. ": public wheel velocity differs")
		Samples += 1
		if Position == Expected then Exact += 1 end
		for _, Action in Case.actions do
			if Action.frame ~= Frame then continue end
			if Action.wheel then Dispatch({ type = "wheel", x = 100, y = 100, notches = Action.wheel }) end
			if Action.reset then Scroll:ResetScrollVelocity() end
			if Action.position then Scroll.CanvasPosition = Vector2.new(0, Action.position) end
			if Action.samePosition then Scroll.CanvasPosition = Scroll.CanvasPosition end
			if Action.enabled ~= nil then Scroll.ScrollingEnabled = Action.enabled end
			if Action.canvas then Scroll.CanvasSize = UDim2.fromOffset(Case.canvas[1] / Scale, Action.canvas) end
		end
	end
	Root:Destroy()
end
_G.Samples = Samples
"#;
    let function = lua.load(source).set_name("=Test").set_environment(env).into_function().unwrap();
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).unwrap();
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("scroll physics: {message}");
    }
    let shared = engine.lua.borrow().shared.clone().unwrap();
    let samples: f64 = shared.get::<LuaTable>("_G").unwrap().get("Samples").unwrap();
    assert!(samples > 500.0, "only {samples} Studio frames replayed");
}

/// runtime/tests/presentation.luau
#[test]
fn presentation_ownership_and_handoff() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local Scroll = Instance.new("ScrollingFrame", Root)
Scroll.Size = UDim2.fromOffset(400,400)
Scroll.CanvasSize = UDim2.fromOffset(400,2000)
local Button = Instance.new("TextButton", Scroll)
Button.Size = UDim2.fromOffset(100,40)
Button.Position = UDim2.fromOffset(20,700)
UpdateAll()
Flush()
assert(Snapshot() == nil)
Enable(true)
assert(Apply({version=1,seq=0,scrolls={}}, "input"))
local function State()
 for _, Row in Snapshot().scrolls do
  if Row.id == Serial(Scroll) then return Row end
 end
 error("missing scroll")
end
local function Packet(Seq, Y, Target, Epoch)
 local Row = State()
 return {version=1,seq=Seq,scrolls={{id=Row.id,epoch=Epoch or Row.epoch,position={0,Y},velocity={0,20},target={0,Target or Y}}}}
end
local Container = Instance.new("Frame", Root)
Container.Size = UDim2.fromOffset(400,400)
Scroll.Parent = Container
UpdateAll()
Scroll.Interactable = false
assert(not State().enabled, "noninteractable scroller cannot accept presentation ownership")
assert(not Apply(Packet(0,20),"input") and Scroll.CanvasPosition.Y==0)
Scroll.Interactable = true
Container.Interactable = false
assert(not State().enabled, "noninteractable ancestry cannot accept presentation ownership")
assert(not Apply(Packet(0,20),"input") and Scroll.CanvasPosition.Y==0)
Container.Interactable = true
local Initial = State()
assert(Initial.enabled, "simple scroller must support presentation")
local Changes = 0
Scroll:GetPropertyChangedSignal("CanvasPosition"):Connect(function()
 Changes += 1
 Button.Text = tostring(Scroll.CanvasPosition.Y)
 Button.Position = UDim2.fromOffset(20, Scroll.CanvasPosition.Y+20)
end)
assert(Apply(Packet(1,500,600), "input"))
assert(Scroll.CanvasPosition.Y==500 and Button.Text=="500", "input pose must settle derived callbacks")
assert(Button.AbsolutePosition.Y==20, "derived layout must settle before hit dispatch")
local Clicked = false
Button.MouseButton1Click:Connect(function() Clicked=true end)
Dispatch({type="down",x=40,y=30,button=1})
Dispatch({type="up",x=40,y=30,button=1})
assert(Clicked, "click must hit the presented virtual row")
local Before = Changes
Step(.1)
Flush()
assert(Changes==Before and Scroll.CanvasPosition.Y==500, "owned pose must not run a second spring")
Apply(Packet(2,550,650), "frame")
assert(Scroll.CanvasPosition.Y==500, "frame pose must await PreRender")
StepDisplay(1/60)
assert(Scroll.CanvasPosition.Y==550)
local Older = Packet(2,100)
assert(not Apply(Older,"input") and Scroll.CanvasPosition.Y==550)
local Epoch = State().epoch
Scroll.CanvasPosition = Vector2.new(0,200)
Flush()
assert(State().epoch>Epoch and not State().owned)
assert(not Apply(Packet(3,600,600,Epoch),"input") and Scroll.CanvasPosition.Y==200)
assert(Apply(Packet(4,600),"input"))
Epoch = State().epoch
Scroll.CanvasSize = UDim2.fromOffset(400,500)
UpdateAll()
Flush()
local Clamped=State()
assert(Clamped.epoch>Epoch and not Clamped.owned and Clamped.position[2]<=Clamped.range[2])
local Bad=Packet(5,50)
Bad.scrolls[1].position[2]=0/0
assert(not Apply(Bad,"input") and not State().owned)
Bad=Packet(6,50);Bad.scrolls[1].id=99999999
assert(not Apply(Bad,"input"))
Scroll.CanvasSize = UDim2.fromOffset(400,2000)
UpdateAll()
local Max=State().range[2]
assert(Apply(Packet(7,Max-20,Max),"input"))
local Taker=Route({Scroll},-1,State().id)
assert(Taker==Scroll, "a client notch reaching the boundary must retain its selected recipient")
Step(.1)
assert(Scroll.CanvasPosition.Y==Max-20)
assert(Apply({version=1,seq=7,scrolls={}},"input"))
assert(State().owned, "equal sequence must not relinquish ownership")
assert(Apply({version=1,seq=8,scrolls={}},"input"))
assert(not State().owned, "fresh complete ownership set must release omitted scrollers")
Scroll.CanvasPosition=Vector2.zero
Route({Scroll},-1)
Step(.1)
assert(Scroll.CanvasPosition.Y>0, "released ownership must restore runtime spring")
Stop(Scroll)
Scroll.CanvasPosition=Vector2.zero
Flush()
local WheelCount, WheelPositions = 0, {}
Scroll.MouseWheelBackward:Connect(function()
 WheelCount += 1
 table.insert(WheelPositions, Scroll.CanvasPosition.Y)
end)
local BeforeBurst = Changes
for N=1,8 do
 local Pose=Packet(10+N, N*10, N*100)
 assert(Apply(Pose,"wheel"))
 Dispatch({type="wheel",x=200,y=200,notches=-1,presentationTaker=State().id})
end
assert(Changes==BeforeBurst and Scroll.CanvasPosition.Y==0, "wheel burst must not publish intermediate poses")
assert(WheelCount==8, "every wheel callback must survive coalesced presentation")
for _, Y in WheelPositions do assert(Y==0, "wheel callbacks must observe current logical pose") end
StepDisplay(1/60)
assert(Changes==BeforeBurst+1 and Scroll.CanvasPosition.Y==80, "wheel burst commits latest pose once in PreRender")
assert(Apply(Packet(19,120,900),"wheel"))
assert(Apply(Packet(20,140,900),"input"))
Clicked=false
Dispatch({type="down",x=40,y=30,button=1})
Dispatch({type="up",x=40,y=30,button=1})
assert(Clicked and Button.Text=="140", "discrete barrier must settle virtualized content after queued wheels")
StepDisplay(1/60)
assert(Scroll.CanvasPosition.Y==140, "queued older wheel cannot rewind a discrete pose")
local Handoff=Packet(21,300,30)
Handoff.scrolls[1].velocity={0,-200}
assert(Apply(Handoff,"input"))
local CountBeforeHandoff=WheelCount
local ForwardCount=0
Scroll.MouseWheelForward:Connect(function() ForwardCount+=1 end)
assert(Apply({version=1,seq=22,scrolls={}},"input"))
assert(not State().owned and State().target[2]==30 and State().velocity[2]==-200,
 "voluntary release must preserve accepted target and velocity")
Dispatch({type="wheel",x=200,y=200,notches=1})
assert(State().target[2]==0, "native wheel after handoff must accumulate from retained target")
assert(WheelCount==CountBeforeHandoff and ForwardCount==1, "handoff must preserve exactly the actual wheel callback")
for _=1,120 do StepDisplay(1/120) end
assert(Scroll.CanvasPosition.Y==0, "native spring must finish the released target")
local Pausing = Packet(23,500,600)
assert(Apply(Pausing,"input"))
Scroll.ScrollingEnabled = false
local Paused = State()
assert(not Paused.owned and not Paused.enabled and Paused.epoch>Pausing.scrolls[1].epoch,
 "disabling must invalidate browser ownership")
assert(Paused.target[2]==600 and Paused.velocity[2]==20,
 "disabling must retain the accepted destination and derivative for runtime resume")
Step(.5)
assert(Scroll.CanvasPosition.Y==500, "browser-owned spring must stay paused while disabled")
assert(not Apply(Pausing,"input"), "stale browser pose must not overwrite the pause")
Scroll.ScrollingEnabled = true
Step(1/60)
assert(Scroll.CanvasPosition.Y>500 and Scroll.CanvasPosition.Y<600,
 "enabling must resume the accepted browser spring")
for _=1,60 do Step(1/60) end
assert(Scroll.CanvasPosition.Y==600, "resumed browser spring must reach its original destination")
assert(Apply(Packet(24,500,600),"input"))
Scroll.ScrollingEnabled = false
Scroll.CanvasPosition = Vector2.new(0,450)
Scroll.ScrollingEnabled = true
Step(.5)
assert(Scroll.CanvasPosition.Y==450, "script position while paused must cancel the retained spring")
Enable(false)
assert(Snapshot()==nil)
Scroll.CanvasPosition=Vector2.zero
Route({Scroll},-1)
Step(.1)
assert(Scroll.CanvasPosition.Y>0, "disabled mode must preserve the original server spring")
"#,
    );
}

/// A story that rebuilds its UI leaves the old ScrollingFrames outside the DataModel, alive while a
/// script references them: the snapshot lists only frames in the DataModel (a frame that comes
/// back is listed again, with its state), and a freed frame's presentation state is dropped.
#[test]
fn presentation_lists_only_frames_in_the_data_model() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local function Make(Name)
 local Holder = Instance.new("Frame", Root)
 Holder.Name = Name
 Holder.Size = UDim2.fromOffset(400,400)
 local Scroll = Instance.new("ScrollingFrame", Holder)
 Scroll.Size = UDim2.fromOffset(400,400)
 Scroll.CanvasSize = UDim2.fromOffset(400,2000)
 return Holder, Scroll
end
local Kept, KeptScroll = Make("Kept")
local Removed, RemovedScroll = Make("Removed")
UpdateAll()
Flush()
Enable(true)
local function Listed()
 local Ids = {}
 for _, Row in Snapshot().scrolls do Ids[Row.id] = Row end
 return Ids
end
assert(Listed()[Serial(KeptScroll)] and Listed()[Serial(RemovedScroll)])
Removed.Parent = nil
UpdateAll()
assert(Listed()[Serial(KeptScroll)] and not Listed()[Serial(RemovedScroll)], "a frame outside the DataModel is not listed")
Removed.Parent = Root
UpdateAll()
local Row = Listed()[Serial(RemovedScroll)]
assert(Row and Row.enabled and Row.range[2] > 1000, "a frame that comes back is listed again")

for Index = 1, 20 do
 local Holder, Scroll = Make("Old" .. Index)
 UpdateAll()
 assert(Listed()[Serial(Scroll)])
 Holder.Parent = nil
end
UpdateAll()
Snapshot()
"#,
    );
    let presented = || super::get(&engine).unwrap().scroll.presented_count();
    assert_eq!(presented(), 22);
    lua.gc_collect().unwrap();
    lua.gc_collect().unwrap();
    // (the 20 removed holders with their frames, and the test script)
    assert_eq!(engine_lua::raw::collect(&lua, &engine).unwrap(), 41);
    assert_eq!(presented(), 2, "freed frames keep no presentation state");
}

/// Cached `PresentationSnapshot` matches an uncached rebuild across unchanged frames, incrementing
/// empty-packet `seq` numbers, leaf Workspace mutations, and every scroll-relevant invalidation.
#[test]
fn presentation_snapshot_cache_hits_and_invalidates_exactly() {
    let (lua, engine) = start(900.0, 400.0);
    let input = super::get(&engine).unwrap();
    let assert_matches_fresh = |label: &str| {
        let cx = super::Cx { lua: &lua, engine: &engine, i: &input };
        let cached = super::scrolling::snapshot_with_cache(&cx, true);
        let fresh = super::scrolling::snapshot_with_cache(&cx, false);
        assert_eq!(cached, fresh, "snapshot mismatch after {label}");
    };
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local Holder = Instance.new("Frame", Root)
Holder.Size = UDim2.fromOffset(400, 400)
local Scroll = Instance.new("ScrollingFrame", Holder)
Scroll.Size = UDim2.fromOffset(400, 400)
Scroll.CanvasSize = UDim2.fromOffset(400, 2000)
_G._Root, _G._Holder, _G._Scroll = Root, Holder, Scroll
UpdateAll()
Flush()
Enable(true)
"#,
    );
    let hits = || input.scroll.snapshot_hits();
    let cx = super::Cx { lua: &lua, engine: &engine, i: &input };
    let first = super::scrolling::snapshot_with_cache(&cx, true).unwrap();
    assert_eq!(hits(), 0);
    let second = super::scrolling::snapshot_with_cache(&cx, true).unwrap();
    assert_eq!(hits(), 1);
    assert_eq!(first, second);

    // Incrementing `seq` with an empty packet keeps the cached rows and needs no settle flush
    let empty_pkt = json!({ "version": 1, "seq": 5, "scrolls": [] });
    assert!(input.apply_presentation(&lua, &engine, &empty_pkt, "frame").unwrap());
    let flushed = super::scrolling::flush_presentation(&cx).unwrap();
    assert!(!flushed, "empty packet with no owned scrollers should not trigger settle");
    let after_seq = super::scrolling::snapshot_with_cache(&cx, true).unwrap();
    assert_eq!(hits(), 2, "seq-only advance should still hit snapshot cache");
    assert_eq!(after_seq["seq"], json!(5));
    assert_eq!(after_seq["scrolls"], first["scrolls"]);

    // Leaf Workspace spawns/destroys leave the cached snapshot intact
    run(
        &lua,
        &engine,
        r#"
local P = Instance.new("Part")
P.Parent = workspace
P.Parent = nil
"#,
    );
    let _ = super::scrolling::snapshot_with_cache(&cx, true).unwrap();
    assert_eq!(hits(), 3, "leaf Workspace hierarchy churn should not bust snapshot cache");

    // Every scroll-relevant mutation invalidates cleanly and matches an uncached snapshot
    for (label, script) in [
        ("CanvasPosition", "_G._Scroll.CanvasPosition = Vector2.new(0, 120)"),
        ("ScrollingEnabled false", "_G._Scroll.ScrollingEnabled = false"),
        ("ScrollingEnabled true", "_G._Scroll.ScrollingEnabled = true"),
        ("ScrollingDirection X", "_G._Scroll.ScrollingDirection = Enum.ScrollingDirection.X"),
        ("ScrollingDirection XY", "_G._Scroll.ScrollingDirection = Enum.ScrollingDirection.XY"),
        ("CanvasSize layout", "_G._Scroll.CanvasSize = UDim2.fromOffset(400, 3000); UpdateAll()"),
        ("ancestor Interactable false", "_G._Holder.Interactable = false"),
        ("ancestor Interactable true", "_G._Holder.Interactable = true"),
        ("ancestor Visible false", "_G._Holder.Visible = false; UpdateAll()"),
        ("ancestor Visible true", "_G._Holder.Visible = true; UpdateAll()"),
        ("ScreenGui Enabled false", "_G._Root.Enabled = false; UpdateAll()"),
        ("ScreenGui Enabled true", "_G._Root.Enabled = true; UpdateAll()"),
        ("reparent out", "_G._Holder.Parent = nil; UpdateAll()"),
        ("reparent in", "_G._Holder.Parent = _G._Root; UpdateAll()"),
    ] {
        run(&lua, &engine, script);
        assert_matches_fresh(label);
    }
}

/// TextBox focus, caret placement, multi-click selection, editing keys and the clipboard rules of
/// runtime/input/textbox.luau (measured: caret.mjs, caret2.mjs, textbox-focus.mjs).
#[test]
fn textbox_focus_caret_and_editing() {
    let (lua, engine) = start(900.0, 400.0);
    run(
        &lua,
        &engine,
        r#"
local UIS = game:GetService("UserInputService")
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local T = Instance.new("TextBox")
T.Position = UDim2.fromOffset(100, 100)
T.Size = UDim2.fromOffset(600, 80)
T.Font = Enum.Font.SourceSans
T.TextSize = 48
T.TextXAlignment = Enum.TextXAlignment.Left
T.ClearTextOnFocus = false
T.Text = "hello world"
T.Parent = Root
local Log = {}
T.Focused:Connect(function() table.insert(Log, "Focused") end)
T.FocusLost:Connect(function(Enter, Input) table.insert(Log, `FocusLost {Enter} {Input and Input.UserInputType.Name}`) end)
UIS.TextBoxFocused:Connect(function() table.insert(Log, "UIS.TextBoxFocused") end)
UIS.TextBoxFocusReleased:Connect(function() table.insert(Log, "UIS.TextBoxFocusReleased") end)
UpdateAll()
-- CaptureFocus: caret at the end, no selection
T:CaptureFocus()
assert(T.CursorPosition == 12 and T.SelectionStart == -1 and T:IsFocused() and UIS:GetFocusedTextBox() == T)
-- Script writes clamp to #Text + 1; a Text write keeps the caret unless past the end
T.CursorPosition = 100
assert(T.CursorPosition == 12)
T.Text = "hello"
assert(T.CursorPosition == 6)
T.Text = "hello world"
-- A click places the caret at the boundary 2/3 into a character; a double click selects the word;
-- a triple click the whole text
Dispatch({ type = "down", x = 105, y = 140, button = 1 })
Dispatch({ type = "up", x = 105, y = 140, button = 1 })
assert(T.CursorPosition == 1 and T.SelectionStart == -1, `click: {T.CursorPosition} {T.SelectionStart}`)
Dispatch({ type = "down", x = 150, y = 140, button = 1 })
Dispatch({ type = "up", x = 150, y = 140, button = 1 })
Dispatch({ type = "down", x = 150, y = 140, button = 1 })
Dispatch({ type = "up", x = 150, y = 140, button = 1 })
assert(T.SelectionStart == 1 and T.CursorPosition == 6, `double click: {T.SelectionStart} {T.CursorPosition}`)
Dispatch({ type = "down", x = 150, y = 140, button = 1 })
Dispatch({ type = "up", x = 150, y = 140, button = 1 })
assert(T.SelectionStart == 1 and T.CursorPosition == 12, "triple click selects everything")
-- Typing replaces the selection; keys edit
Dispatch({ type = "text", text = "abc def" })
assert(T.Text == "abc def" and T.CursorPosition == 8)
Dispatch({ type = "key", key = "Backspace", down = true, ctrl = true })
Dispatch({ type = "key", key = "Backspace", down = false })
assert(T.Text == "abc ", T.Text)
Dispatch({ type = "key", key = "Home", down = true })
Dispatch({ type = "key", key = "Home", down = false })
Dispatch({ type = "key", key = "Right", down = true, shift = true })
Dispatch({ type = "key", key = "Right", down = false })
assert(T.CursorPosition == 2 and T.SelectionStart == 1)
Dispatch({ type = "key", key = "C", down = true, ctrl = true })
Dispatch({ type = "key", key = "C", down = false, ctrl = true })
Dispatch({ type = "key", key = "End", down = true })
Dispatch({ type = "key", key = "End", down = false })
Dispatch({ type = "key", key = "V", down = true, ctrl = true })
Dispatch({ type = "key", key = "V", down = false, ctrl = true })
assert(T.Text == "abc a", T.Text)
-- A client keeps a newline typed into a single-line box (measured); Return releases focus (FocusLost(true, key input))
Dispatch({ type = "text", text = "\n" })
assert(T.Text == "abc a\n")
T.Text = "abc a"
Dispatch({ type = "key", key = "Return", down = true })
Dispatch({ type = "key", key = "Return", down = false })
assert(not T:IsFocused() and T.CursorPosition == -1 and T.SelectionStart == -1)
Flush()
local Expected = "Focused,UIS.TextBoxFocused,FocusLost true Keyboard,UIS.TextBoxFocusReleased"
assert(table.concat(Log, ",") == Expected, table.concat(Log, ","))
-- A click elsewhere releases a clicked box (FocusLost(false, input)) before UIS.InputBegan
table.clear(Log)
UIS.InputBegan:Connect(function(Input) if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, "UIS.InputBegan") end end)
Dispatch({ type = "down", x = 150, y = 140, button = 1 })
Dispatch({ type = "up", x = 150, y = 140, button = 1 })
Dispatch({ type = "down", x = 800, y = 300, button = 1 })
Dispatch({ type = "up", x = 800, y = 300, button = 1 })
local Joined = table.concat(Log, ",")
assert(Joined == "Focused,UIS.TextBoxFocused,UIS.InputBegan,FocusLost false MouseButton1,UIS.TextBoxFocusReleased,UIS.InputBegan", Joined)
-- Drag selection from the press point
Dispatch({ type = "down", x = 105, y = 140, button = 1 })
Dispatch({ type = "move", x = 300, y = 140 })
Dispatch({ type = "up", x = 300, y = 140, button = 1 })
assert(T.SelectionStart == 1 and T.CursorPosition > 1, `drag: {T.SelectionStart} {T.CursorPosition}`)
"#,
    );
}

/// Draggable (measured, drag.mjs): DragBegin before InputBegan, Position follows the mouse in
/// offset, DragStopped(x, y) before InputEnded; UIDragDetector is inert in edit mode.
#[test]
fn draggable_and_drag_detector() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local D = Instance.new("Frame")
D.Position = UDim2.new(0.1, 50, 0, 50)
D.Size = UDim2.fromOffset(100, 100)
D.Active = true
D.Draggable = true
D.Parent = Root
local Log = {}
D.DragBegin:Connect(function(Start) table.insert(Log, `DragBegin {Start.X.Offset}`) end)
D.InputBegan:Connect(function(Input) if Input.UserInputType ~= Enum.UserInputType.MouseMovement then table.insert(Log, `InputBegan {Input.UserInputType.Name}`) end end)
D.DragStopped:Connect(function(X, Y) table.insert(Log, `DragStopped {X} {Y}`) end)
D.InputEnded:Connect(function(Input) if Input.UserInputType ~= Enum.UserInputType.MouseMovement then table.insert(Log, `InputEnded {Input.UserInputType.Name}`) end end)
local P = Instance.new("Frame")
P.Position = UDim2.fromOffset(400, 300)
P.Size = UDim2.fromOffset(100, 100)
P.Parent = Root
local Detector = Instance.new("UIDragDetector")
Detector.Parent = P
local Started = false
Detector.DragStart:Connect(function() Started = true end)
UpdateAll()
Dispatch({ type = "down", x = 150, y = 100, button = 1 })
Dispatch({ type = "move", x = 170, y = 130 })
StepDisplay(1/60)
assert(D.Position == UDim2.new(0.1, 70, 0, 80), tostring(D.Position))
Dispatch({ type = "up", x = 175, y = 135, button = 1 })
Flush()
local Joined = table.concat(Log, ",")
assert(Joined == "DragBegin 50,InputBegan MouseButton1,DragStopped 175 135,InputEnded MouseButton1", Joined)
Dispatch({ type = "down", x = 450, y = 350, button = 1 })
Dispatch({ type = "move", x = 480, y = 350 })
StepDisplay(1/60)
Dispatch({ type = "up", x = 480, y = 350, button = 1 })
Flush()
assert(not Started and P.Position == UDim2.fromOffset(400, 300), "UIDragDetector is inert in edit mode")
"#,
    );
}

/// runtime/tests/native_clipboard.luau: a cut in one input batch precedes the host clipboard
/// echo, an external paste is used as is, and each copy reaches exactly one reply.
#[test]
fn session_clipboard_bridge() {
    let (lua, engine) = start(640.0, 480.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local Box = Instance.new("TextBox", Root)
Box.Size = UDim2.fromOffset(300, 40)
Box.Text = "copy me"
Box.ClearTextOnFocus = false
_G.Box = Box
UpdateAll()
"#,
    );
    let project_host = lua.create_table().unwrap();
    let project = crate::engine::story::Project {
        host: project_host,
        hierarchy: None,
        mount_time: 0.0,
        started: std::time::Instant::now(),
        plugin_widgets: None,
        sources: Default::default(),
        roster: None,
    };
    let story = crate::engine::story::Story::empty(&lua).unwrap();
    let mut session = Session::new(&engine, project, story, [0.18, 0.18, 0.18], true);
    let shortcut = |key: &str| vec![json!({ "type": "key", "key": key, "down": true, "ctrl": true }), json!({ "type": "key", "key": key, "down": false, "ctrl": true })];
    let text = || -> String {
        let shared = engine.lua.borrow().shared.clone().unwrap();
        let g: LuaTable = shared.get("_G").unwrap();
        let LuaValue::UserData(ud) = g.get::<LuaValue>("Box").unwrap() else { panic!() };
        let id = engine_lua::raw::instance_of_ud(&ud).unwrap();
        let name = engine.reflection.name_id("Text").unwrap();
        engine.state.borrow().dom.raw_get(id, name).unwrap().as_str().unwrap().to_string()
    };
    run(&lua, &engine, "_G.Box:CaptureFocus()");
    let mut events = shortcut("A");
    events.extend(shortcut("X"));
    events.push(json!({ "type": "paste", "text": "stale OS" }));
    let reply = session.frame(&lua, 0.0, None, &events);
    assert_eq!(reply["type"], "frame", "{reply}");
    assert_eq!(text(), "copy me", "same-batch cut/paste used stale host clipboard");
    assert_eq!(reply["clipboard"], "copy me", "cut did not echo the selected text");
    let mut events = shortcut("A");
    events.push(json!({ "type": "paste", "text": "external" }));
    let reply = session.frame(&lua, 0.0, None, &events);
    assert_eq!(text(), "external", "external host clipboard paste was discarded");
    assert!(reply.get("clipboard").is_none(), "paste should not emit a copy notification");
    let mut events = shortcut("A");
    events.extend(shortcut("C"));
    let reply = session.frame(&lua, 0.0, None, &events);
    assert_eq!(reply["clipboard"], "external", "copy did not echo the selected text");
    let reply = session.frame(&lua, 0.0, None, &[]);
    assert!(reply.get("clipboard").is_none(), "clipboard notification was repeated");
}

/// --actions click / drag (input/actions.rs): nodes located by path when the timeline reaches the
/// action (a button that moved is still hit), a visible node preferred over a hidden namesake, a
/// drag's moves spread over its duration; unknown and ambiguous paths fail the run by name after
/// the rest of the timeline ran.
#[test]
fn click_and_drag_actions_target_nodes() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui")
Root.Name = "RInterfaceStory"
Root.IgnoreGuiInset = true
Root.Parent = game:GetService("CoreGui")
local Target = Instance.new("Frame")
Target.Name = "StoryTarget"
Target.Size = UDim2.fromScale(1, 1)
Target.Parent = Root
local Stack = Instance.new("Frame")
Stack.Name = "Stack"
Stack.Position = UDim2.fromOffset(100, 100)
Stack.Size = UDim2.fromOffset(300, 200)
Stack.Parent = Target
local Button = Instance.new("TextButton")
Button.Name = "Button"
Button.Text = "0"
Button.Size = UDim2.fromOffset(100, 40)
Button.Parent = Stack
Button.Activated:Connect(function() Button.Text = tostring(tonumber(Button.Text) + 1) end)
-- Moves between the clicks: the second click follows it
task.delay(0.3, function() Button.Position = UDim2.fromOffset(150, 120) end)
local Hidden = Instance.new("TextButton")
Hidden.Name = "Button"
Hidden.Visible = false
Hidden.Parent = Target
local Handle = Instance.new("Frame")
Handle.Name = "Handle"
Handle.Position = UDim2.fromOffset(500, 100)
Handle.Size = UDim2.fromOffset(50, 50)
Handle.Active = true
Handle.Draggable = true
Handle.Parent = Target
Handle.DragStopped:Connect(function(X, Y) Handle:SetAttribute("Stopped", `{X} {Y}`) end)
for _, Name in { "TwinA", "TwinB" } do
	local Holder = Instance.new("Frame")
	Holder.Name = Name
	Holder.Position = UDim2.fromOffset(0, 400)
	Holder.Parent = Target
	local Twin = Instance.new("Frame")
	Twin.Name = "Twin"
	Twin.Parent = Holder
end
"#,
    );
    let actions = crate::engine::story::load_actions(
        &lua,
        r#"[
            {"t": 0.1, "type": "click", "node": "StoryTarget.Stack.Button"},
            {"t": 0.5, "type": "click", "target": "Button", "anchor": {"x": 0.25, "y": 0.5}, "offset": {"x": 2, "y": 0}},
            {"t": 0.6, "type": "drag", "from": "Handle", "to": {"x": 600, "y": 200}, "steps": 5, "duration": 0.1},
            {"t": 0.8, "type": "click", "node": "Missing.Button"},
            {"t": 0.8, "type": "click", "node": "Twin"}
        ]"#,
    )
    .unwrap();
    let error = crate::engine::story::run_timeline(&lua, &engine, &actions, 1.0, 1.0, &mut crate::engine::story::input_dispatch).unwrap_err().to_string();
    assert!(error.contains("--actions[3] (click at t=0.8): no GUI node matches \"Missing.Button\"; nodes named \"Button\": CoreGui.RInterfaceStory.StoryTarget.Button, CoreGui.RInterfaceStory.StoryTarget.Stack.Button"), "{error}");
    assert!(error.contains("--actions[4] (click at t=0.8): \"Twin\" matches 2 visible nodes (CoreGui.RInterfaceStory.StoryTarget.TwinA.Twin, CoreGui.RInterfaceStory.StoryTarget.TwinB.Twin); give a longer path"), "{error}");
    assert!(engine.state.borrow().sched.now >= 1.0 - 1e-9, "the timeline ran to the end");
    run(
        &lua,
        &engine,
        r#"
local Target = game:GetService("CoreGui").RInterfaceStory.StoryTarget
assert(Target.Stack.Button.Text == "2", `clicks: {Target.Stack.Button.Text}`)
assert(Target.Handle:GetAttribute("Stopped") == "600 200", `drag stopped at {Target.Handle:GetAttribute("Stopped")}`)
assert(Target.Handle.Position.X.Offset > 540 and Target.Handle.Position.Y.Offset > 140, `dragged to {Target.Handle.Position}`)
"#,
    );
}

/// --actions wheel at a node (input/actions.rs): the point is the node's (with `anchor` / `offset`)
/// when the timeline reaches it, the pointer moves there first as for a click, and the ScrollingFrame
/// there scrolls as one does under a wheel by x, y, wherever the pointer was before. A wheel by x, y
/// is dispatched as it is (the hover state does not follow it).
#[test]
fn wheel_actions_target_nodes() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui")
Root.Name = "RInterfaceStory"
Root.IgnoreGuiInset = true
Root.Parent = game:GetService("CoreGui")
local Target = Instance.new("Frame")
Target.Name = "StoryTarget"
Target.Size = UDim2.fromScale(1, 1)
Target.Parent = Root
local function Scroller(Name, Parent, X, Y)
	local Scroll = Instance.new("ScrollingFrame")
	Scroll.Name = Name
	Scroll.Position = UDim2.fromOffset(X, Y)
	Scroll.Size = UDim2.fromOffset(200, 150)
	Scroll.CanvasSize = UDim2.fromOffset(0, 2000)
	Scroll.Parent = Parent
	Scroll.MouseWheelBackward:Connect(function() Scroll:SetAttribute("Backward", (Scroll:GetAttribute("Backward") or 0) + 1) end)
	Scroll.MouseEnter:Connect(function() Scroll:SetAttribute("Entered", true) end)
end
Scroller("ByXY", Target, 50, 50)
Scroller("ByNode", Target, 300, 50)
local Strip = Instance.new("Frame")
Strip.Name = "Strip"
Strip.Position = UDim2.fromOffset(50, 350)
Strip.Size = UDim2.fromOffset(400, 150)
Strip.Parent = Target
Scroller("Left", Strip, 0, 0)
Scroller("Right", Strip, 200, 0)
"#,
    );
    let actions = crate::engine::story::load_actions(
        &lua,
        r#"[
            {"t": 0.05, "type": "move", "x": 700, "y": 550},
            {"t": 0.1, "type": "wheel", "x": 150, "y": 125, "notches": -1},
            {"t": 0.15, "type": "move", "x": 700, "y": 550},
            {"t": 0.2, "type": "wheel", "node": "StoryTarget.ByNode", "notches": -1},
            {"t": 0.3, "type": "wheel", "target": "Strip", "anchor": {"x": 0.75}, "offset": {"x": -10, "y": 0}, "dy": 200},
            {"t": 0.4, "type": "wheel", "node": "Missing", "notches": -1}
        ]"#,
    )
    .unwrap();
    let result = crate::engine::story::run_timeline(&lua, &engine, &actions, 1.5, 1.5, &mut crate::engine::story::input_dispatch);
    run(
        &lua,
        &engine,
        r#"
local Target = game:GetService("CoreGui").RInterfaceStory.StoryTarget
local function Check(Scroll, Y, Backward, Entered)
	assert(Scroll.CanvasPosition.Y == Y, `{Scroll.Name}: CanvasPosition {Scroll.CanvasPosition}, expected Y {Y}`)
	assert(Scroll:GetAttribute("Backward") == Backward, `{Scroll.Name}: MouseWheelBackward {Scroll:GetAttribute("Backward")}`)
	assert(Scroll:GetAttribute("Entered") == Entered, `{Scroll.Name}: entered {Scroll:GetAttribute("Entered")}`)
end
Check(Target.ByXY, 100, 1, nil)
Check(Target.ByNode, 100, 1, true)
Check(Target.Strip.Right, 200, 2, true)
Check(Target.Strip.Left, 0, nil, nil)
"#,
    );
    assert_eq!(super::get(&engine).unwrap().mouse_location(), (50.0 + 300.0 - 10.0, 350.0 + 75.0), "the pointer moved to the last wheel's point");
    let error = result.unwrap_err().to_string();
    assert!(error.contains("--actions[5] (wheel at t=0.4): no GUI node matches \"Missing\""), "{error}");
}

/// A timeline run to a moment dispatches only what is due by then: an action scheduled later does not run, and a click
/// whose release falls after the moment is still held there (its press went in, its activation did not)
#[test]
fn a_timeline_runs_only_what_is_due_by_its_moment() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui")
Root.Name = "RInterfaceStory"
Root.IgnoreGuiInset = true
Root.Parent = game:GetService("CoreGui")
local Target = Instance.new("Frame")
Target.Name = "StoryTarget"
Target.Size = UDim2.fromScale(1, 1)
Target.Parent = Root
local Window = Instance.new("Frame")
Window.Name = "Window"
Window.Position = UDim2.fromOffset(300, 100)
Window.Size = UDim2.fromOffset(300, 200)
Window.Visible = false
Window.Parent = Target
local Open = Instance.new("TextButton")
Open.Name = "Open"
Open.Position = UDim2.fromOffset(40, 40)
Open.Size = UDim2.fromOffset(160, 60)
Open.Parent = Target
Open.Activated:Connect(function() Window.Visible = true end)
local Held = Instance.new("TextButton")
Held.Name = "Held"
Held.Position = UDim2.fromOffset(40, 200)
Held.Size = UDim2.fromOffset(160, 60)
Held.Parent = Target
Held.MouseButton1Down:Connect(function() Held:SetAttribute("Down", (Held:GetAttribute("Down") or 0) + 1) end)
Held.Activated:Connect(function() Held:SetAttribute("Activated", true) end)
"#,
    );
    let actions = crate::engine::story::load_actions(
        &lua,
        r#"[
            {"t": 1.1, "type": "click", "node": "Held", "hold": 0.3},
            {"t": 10, "type": "click", "node": "Open"}
        ]"#,
    )
    .unwrap();
    crate::engine::story::run_timeline(&lua, &engine, &actions, 1.2, 1.2, &mut crate::engine::story::input_dispatch).unwrap();
    let now = engine.state.borrow().sched.now;
    assert!((now - 1.2).abs() < 1e-6, "the clock stops at the moment: {now}");
    run(
        &lua,
        &engine,
        r#"
local Target = game:GetService("CoreGui").RInterfaceStory.StoryTarget
assert(not Target.Window.Visible, "the click at 10 s ran at 1.2 s")
assert(Target.Held:GetAttribute("Down") == 1, `the press at 1.1 s: {Target.Held:GetAttribute("Down")}`)
assert(Target.Held:GetAttribute("Activated") == nil, "the release at 1.4 s ran at 1.2 s")
"#,
    );
}

/// A bad list is refused before it runs, naming the action
#[test]
fn bad_action_lists_are_refused() {
    let error = crate::engine::story::read_actions(r#"[{"t": 0.1, "type": "move", "x": 1, "y": 2}, {"type": "click", "node": ""}]"#).unwrap_err();
    assert_eq!(error, "--actions[1] (click): click: `node` is empty");
    let error = crate::engine::story::read_actions(r#"[{"type": "move""#).unwrap_err();
    assert!(error.starts_with("--actions: not valid JSON: "), "{error}");
}

/// Replayed keys and mouse buttons (the `--actions` key, down and up events) drive bound InputActions through the
/// engine's input_actions::deliver, after UserInputService's events: Pressed, Released and GetState follow them, a
/// mouse button reaches the binding that names it (MouseLeftButton), and a key a focused TextBox takes reaches no
/// action (r-engine notes "Input actions": measured in a 0.747 client).
#[test]
fn replayed_input_drives_bound_input_actions() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local Log = {}
local UIS = game:GetService("UserInputService")
UIS.InputBegan:Connect(function(Input) table.insert(Log, "began " .. (if Input.KeyCode == Enum.KeyCode.Unknown then Input.UserInputType.Name else Input.KeyCode.Name)) end)
local Context = Instance.new("InputContext")
local function action(Label, KeyCode)
	local Action = Instance.new("InputAction")
	Action.Name = Label
	local Binding = Instance.new("InputBinding")
	Binding.KeyCode = KeyCode
	Binding.Parent = Action
	Action.Parent = Context
	Action.Pressed:Connect(function() table.insert(Log, Label .. " pressed " .. tostring(Action:GetState())) end)
	Action.Released:Connect(function() table.insert(Log, Label .. " released " .. tostring(Action:GetState())) end)
	return Action
end
local Jump = action("jump", Enum.KeyCode.Space)
local Shoot = action("shoot", Enum.KeyCode.MouseLeftButton)
Context.Parent = game:GetService("ReplicatedStorage")
Dispatch({ type = "key", key = "Space", down = true })
Flush()
assert(Jump:GetState() == true, "held")
Dispatch({ type = "key", key = "Space", down = false })
Flush()
assert(Jump:GetState() == false, "released")
Dispatch({ type = "down", x = 10, y = 10, button = 1 })
Flush()
assert(Shoot:GetState() == true, "the left button")
Dispatch({ type = "up", x = 10, y = 10, button = 1 })
Flush()
local Gui = Instance.new("ScreenGui")
local Box = Instance.new("TextBox")
Box.Size = UDim2.fromOffset(200, 40)
Box.Parent = Gui
Gui.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
UpdateAll()
Box:CaptureFocus()
Flush()
Dispatch({ type = "key", key = "Space", down = true })
Flush()
assert(Jump:GetState() == false, "a focused TextBox takes the key")
Dispatch({ type = "key", key = "Space", down = false })
Flush()
local Joined = table.concat(Log, ",")
assert(Joined == "began Space,jump pressed true,jump released false,began MouseButton1,shoot pressed true,shoot released false,began Space", Joined)
"#,
    );
}

/// ContextActionService:SetTitle / SetPosition / SetImage / SetDescription / GetBoundActionInfo /
/// GetAllBoundActionInfo, measured in a playing client (Studio 0.747.0.7471481, desktop / touch /
/// gamepad): no unemulated diagnostics, exact argument errors and info table shape.
#[test]
fn context_action_touch_settings_and_info_match_client() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local CAS = game:GetService("ContextActionService")
local function noop() return Enum.ContextActionResult.Pass end

-- Unbound actions succeed silently; GetBoundActionInfo returns an empty table.
CAS:SetTitle("NoSuch", "Ignored")
CAS:SetPosition("NoSuch", UDim2.fromOffset(10, 20))
CAS:SetImage("NoSuch", "rbxassetid://1")
CAS:SetDescription("NoSuch", "Desc")
assert(next(CAS:GetBoundActionInfo("NoSuch")) == nil, "unbound info must be empty")

-- Bound with createTouchButton = true vs false.
CAS:BindAction("ActTouch", noop, true, Enum.KeyCode.E)
CAS:BindActionAtPriority("ActNoTouch", noop, false, 3000, Enum.KeyCode.Q)
CAS:SetTitle("ActTouch", "Jump!")
CAS:SetImage("ActTouch", "rbxassetid://12345")
CAS:SetDescription("ActTouch", "Does jump")
CAS:SetPosition("ActTouch", UDim2.new(0.5, 10, 0.25, -5))
CAS:SetTitle("ActNoTouch", "HiddenTitle")
CAS:SetPosition("ActNoTouch", UDim2.fromOffset(1, 2))

local info = CAS:GetBoundActionInfo("ActTouch")
assert(info.title == "Jump!", tostring(info.title))
assert(info.image == "rbxassetid://12345", tostring(info.image))
assert(info.description == "Does jump", tostring(info.description))
assert(info.createTouchButton == true, tostring(info.createTouchButton))
assert(info.priorityLevel == 2000, tostring(info.priorityLevel))
assert(info.stackOrder == 1, tostring(info.stackOrder))
assert(info.position == nil, "SetPosition does not add a position field to GetBoundActionInfo")
assert(#info.inputTypes == 1 and info.inputTypes[1] == Enum.KeyCode.E, "inputTypes")

local noTouch = CAS:GetBoundActionInfo("ActNoTouch")
assert(noTouch.title == "HiddenTitle", tostring(noTouch.title))
-- (also in Studio 0.751.630, recorded through documented APIs: the recording docs_input_play_1, "GetBoundActionInfo fields")
assert(noTouch.createTouchButton == nil, "createTouchButton omitted when false")
assert(noTouch.priorityLevel == 3000 and noTouch.stackOrder == 2)

local all = CAS:GetAllBoundActionInfo()
assert(all.ActTouch and all.ActTouch.title == "Jump!" and all.ActNoTouch and all.ActNoTouch.title == "HiddenTitle")

-- String parameter coercion (measured: numbers, booleans, tables stringify).
CAS:SetTitle("ActTouch", 456)
assert(CAS:GetBoundActionInfo("ActTouch").title == "456")
CAS:SetTitle("ActTouch", true)
assert(CAS:GetBoundActionInfo("ActTouch").title == "true")
CAS:SetTitle("ActTouch", {})
assert(CAS:GetBoundActionInfo("ActTouch").title == "{}")

-- Rebinding clears title/image/description; stackOrder is the binding's place in the list by priority (measured, r-engine
-- issue 74: 1 here, below ActNoTouch's 3000)
CAS:BindAction("ActTouch", noop, true, Enum.KeyCode.F)
local rebound = CAS:GetBoundActionInfo("ActTouch")
assert(rebound.title == nil and rebound.image == nil and rebound.description == nil, "rebind resets touch settings")
assert(rebound.stackOrder == 1 and rebound.inputTypes[1] == Enum.KeyCode.F, tostring(rebound.stackOrder))

-- Argument validation order and messages (arg 2 checked before arg 1).
local function expectErr(expected, fn, ...)
	local ok, err = pcall(fn, ...)
	assert(not ok and string.find(tostring(err), expected, 1, true), `expected "{expected}", got ok={ok} err={err}`)
end
expectErr("Argument 2 missing or nil", CAS.SetTitle, CAS)
expectErr("Argument 2 missing or nil", CAS.SetTitle, CAS, "ActTouch")
expectErr("Argument 2 missing or nil", CAS.SetTitle, CAS, "ActTouch", nil)
expectErr("Argument 1 missing or nil", CAS.SetTitle, CAS, nil, "Ok")
expectErr("Argument 2 missing or nil", CAS.SetPosition, CAS)
expectErr("Argument 2 missing or nil", CAS.SetPosition, CAS, "ActTouch")
expectErr("Argument 2 missing or nil", CAS.SetPosition, CAS, "ActTouch", nil)
expectErr("Argument 1 missing or nil", CAS.SetPosition, CAS, nil, UDim2.new())
expectErr("Unable to cast string to UDim2", CAS.SetPosition, CAS, "ActTouch", "bad")
expectErr("Unable to cast Vector2 to UDim2", CAS.SetPosition, CAS, "ActTouch", Vector2.new(1, 2))

CAS:UnbindAction("ActTouch")
assert(next(CAS:GetBoundActionInfo("ActTouch")) == nil)
CAS:UnbindAllActions()
assert(next(CAS:GetAllBoundActionInfo()) == nil)
"#,
    );
    let unemulated = engine.state.borrow().output.unemulated();
    assert!(unemulated.is_empty(), "ContextActionService setters must not report unemulated: {unemulated:?}");
}

/// Horizontal and Shift+wheel scrolling rules measured in a playing client (Studio 0.747.0.7471481):
/// X-only frames (including Battle Pass's AutomaticCanvasSize=X shape), XY frames with/without Shift,
/// vertical-ancestor priority on nested scrollers, ancestor-only pass-through, and the X spring.
#[test]
fn horizontal_and_shift_wheel_match_client() {
    let (lua, engine) = start(1600.0, 1000.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
Root.Parent = game:GetService("CoreGui")

local function makeScroller(name, x, y, w, h, cw, ch, dir, props, parent)
	local s = Instance.new("ScrollingFrame")
	s.Name = name
	s.Position = UDim2.fromOffset(x, y)
	s.Size = UDim2.fromOffset(w, h)
	s.CanvasSize = UDim2.fromOffset(cw, ch)
	s.ScrollingDirection = dir
	s.BorderSizePixel = 0
	s.ScrollBarThickness = 0
	for k, v in props or {} do s[k] = v end
	s.Parent = parent or Root
	return s
end

local Catcher = makeScroller("Catcher", 0, 0, 1500, 900, 1500, 5000, Enum.ScrollingDirection.Y, { ZIndex = -5 })
local X_Xonly = makeScroller("X_Xonly", 20, 20, 200, 150, 1500, 150, Enum.ScrollingDirection.X)
local X_Auto = makeScroller("X_Auto", 250, 20, 200, 150, 0, 0, Enum.ScrollingDirection.X, {
	AutomaticCanvasSize = Enum.AutomaticSize.X,
	ScrollBarThickness = 6,
	HorizontalScrollBarInset = Enum.ScrollBarInset.Always,
})
local Wide = Instance.new("Frame")
Wide.Size = UDim2.fromOffset(1500, 100)
Wide.Parent = X_Auto
local XY_Xonly = makeScroller("XY_Xonly", 480, 20, 200, 150, 1500, 100, Enum.ScrollingDirection.XY)
local XY_XonlyBar = makeScroller("XY_XonlyBar", 710, 20, 200, 150, 1500, 150, Enum.ScrollingDirection.XY, { ScrollBarThickness = 12 })
local XY_Both = makeScroller("XY_Both", 940, 20, 200, 150, 1500, 1500, Enum.ScrollingDirection.XY)
local X_Both = makeScroller("X_Both", 20, 220, 200, 150, 1500, 1500, Enum.ScrollingDirection.X)
local X_Yonly = makeScroller("X_Yonly", 250, 220, 200, 150, 200, 1500, Enum.ScrollingDirection.X)
local Y_Both = makeScroller("Y_Both", 480, 220, 200, 150, 1500, 1500, Enum.ScrollingDirection.Y)
local X_Disabled = makeScroller("X_Disabled", 710, 220, 200, 150, 1500, 150, Enum.ScrollingDirection.X, { ScrollingEnabled = false })

local OuterY = makeScroller("OuterY", 940, 220, 300, 250, 300, 1500, Enum.ScrollingDirection.Y)
local InnerX_in_Y = makeScroller("InnerX_in_Y", 20, 20, 200, 150, 1500, 150, Enum.ScrollingDirection.X, nil, OuterY)

local OuterY0 = makeScroller("OuterY0", 20, 420, 300, 250, 300, 250, Enum.ScrollingDirection.Y)
local InnerX_in_Y0 = makeScroller("InnerX_in_Y0", 20, 20, 200, 150, 1500, 150, Enum.ScrollingDirection.X, nil, OuterY0)

local OuterX2 = makeScroller("OuterX2", 360, 420, 300, 250, 1500, 250, Enum.ScrollingDirection.X)
local InnerX2 = makeScroller("InnerX2", 20, 20, 200, 150, 350, 150, Enum.ScrollingDirection.X, nil, OuterX2)

local OuterX3 = makeScroller("OuterX3", 700, 420, 300, 250, 1500, 250, Enum.ScrollingDirection.X)
local InnerY3 = makeScroller("InnerY3", 20, 20, 200, 150, 200, 350, Enum.ScrollingDirection.Y, nil, OuterX3)

local BackY = makeScroller("BackY", 1040, 420, 300, 250, 300, 1500, Enum.ScrollingDirection.Y, { ZIndex = 1 })
local FrontX = makeScroller("FrontX", 1060, 440, 200, 150, 350, 150, Enum.ScrollingDirection.X, { ZIndex = 5 })

UpdateAll()
local all = { Catcher, X_Xonly, X_Auto, XY_Xonly, XY_XonlyBar, XY_Both, X_Both, X_Yonly, Y_Both, X_Disabled, OuterY, InnerX_in_Y, OuterY0, InnerX_in_Y0, OuterX2, InnerX2, OuterX3, InnerY3, BackY, FrontX }

local function settle()
	for _ = 1, 45 do Step(1 / 60) end
	UpdateAll()
end

local function wheelAt(target, notches, shiftKey, startPos)
	for _, f in all do
		Stop(f)
		f.CanvasPosition = Vector2.zero
	end
	if startPos then
		for f, pos in startPos do f.CanvasPosition = pos end
	end
	UpdateAll()
	local x = target.AbsolutePosition.X + target.AbsoluteSize.X * 0.5
	local y = target.AbsolutePosition.Y + target.AbsoluteSize.Y * 0.5
	local send = Dispatch
	if shiftKey then
		send({ type = "key", key = shiftKey, down = true })
	end
	send({ type = "wheel", x = x, y = y, notches = notches })
	settle()
	if shiftKey then
		send({ type = "key", key = shiftKey, down = false })
	end
end

-- X-only and auto-sized AutomaticCanvasSize=X frames scroll horizontally on normal wheel.
wheelAt(X_Xonly, -1)
assert(X_Xonly.CanvasPosition == Vector2.new(100, 0), `X_Xonly: {X_Xonly.CanvasPosition}`)
wheelAt(X_Xonly, 1, nil, { [X_Xonly] = Vector2.new(300, 0) })
assert(X_Xonly.CanvasPosition == Vector2.new(200, 0), `X_Xonly fwd: {X_Xonly.CanvasPosition}`)
wheelAt(X_Auto, -1)
assert(X_Auto.CanvasPosition == Vector2.new(100, 0), `X_Auto: {X_Auto.CanvasPosition}`)

-- XY with strictly X overflow scrolls X; XY with small Y overflow (12 px from bar) scrolls Y without Shift and X with Shift.
wheelAt(XY_Xonly, -1)
assert(XY_Xonly.CanvasPosition == Vector2.new(100, 0), `XY_Xonly: {XY_Xonly.CanvasPosition}`)
wheelAt(XY_XonlyBar, -1)
assert(XY_XonlyBar.CanvasPosition == Vector2.new(0, 12), `XY_XonlyBar: {XY_XonlyBar.CanvasPosition}`)
wheelAt(XY_XonlyBar, -1, "LeftShift")
assert(XY_XonlyBar.CanvasPosition == Vector2.new(100, 0), `XY_XonlyBar + Shift: {XY_XonlyBar.CanvasPosition}`)

-- XY with both axes: Y without Shift, X with LeftShift or RightShift; at end of Y does not spill to X.
wheelAt(XY_Both, -1)
assert(XY_Both.CanvasPosition == Vector2.new(0, 100), `XY_Both: {XY_Both.CanvasPosition}`)
wheelAt(XY_Both, -1, "LeftShift")
assert(XY_Both.CanvasPosition == Vector2.new(100, 0), `XY_Both + LeftShift: {XY_Both.CanvasPosition}`)
wheelAt(XY_Both, -1, "RightShift")
assert(XY_Both.CanvasPosition == Vector2.new(100, 0), `XY_Both + RightShift: {XY_Both.CanvasPosition}`)
wheelAt(XY_Both, 1, "LeftShift", { [XY_Both] = Vector2.new(300, 300) })
assert(XY_Both.CanvasPosition == Vector2.new(200, 300), `XY_Both + Shift fwd: {XY_Both.CanvasPosition}`)
wheelAt(XY_Both, -1, nil, { [XY_Both] = Vector2.new(0, 1350) })
assert(XY_Both.CanvasPosition == Vector2.new(0, 1350) and Catcher.CanvasPosition.Y == 0, "XY at Y-end does not spill to X or sibling")

-- Direction X with both overflows scrolls X; direction X with Y-only overflow does not move; direction Y + Shift does not move.
wheelAt(X_Both, -1)
assert(X_Both.CanvasPosition == Vector2.new(100, 0), `X_Both: {X_Both.CanvasPosition}`)
wheelAt(X_Yonly, -1)
assert(X_Yonly.CanvasPosition == Vector2.zero and Catcher.CanvasPosition.Y == 0, `X_Yonly: {X_Yonly.CanvasPosition}`)
wheelAt(Y_Both, -1, "LeftShift")
assert(Y_Both.CanvasPosition == Vector2.zero and Catcher.CanvasPosition.Y == 0, `Y_Both + Shift: {Y_Both.CanvasPosition}`)

-- Disabled X frame is skipped so sibling behind it scrolls.
wheelAt(X_Disabled, -1)
assert(X_Disabled.CanvasPosition == Vector2.zero and Catcher.CanvasPosition.Y == 100, `X_Disabled -> Catcher: {Catcher.CanvasPosition}`)

-- Nested: vertical ancestor wins over horizontal child without Shift; Shift overrides to scroll child X.
wheelAt(InnerX_in_Y, -1)
assert(InnerX_in_Y.CanvasPosition == Vector2.zero and OuterY.CanvasPosition == Vector2.new(0, 100), `InnerX_in_Y -> OuterY: {InnerX_in_Y.CanvasPosition} / {OuterY.CanvasPosition}`)
wheelAt(InnerX_in_Y, -1, "LeftShift")
assert(InnerX_in_Y.CanvasPosition == Vector2.new(100, 0) and OuterY.CanvasPosition == Vector2.zero, `InnerX_in_Y + Shift: {InnerX_in_Y.CanvasPosition}`)

-- Nested: non-overflowing vertical ancestor does not block horizontal child.
wheelAt(InnerX_in_Y0, -1)
assert(InnerX_in_Y0.CanvasPosition == Vector2.new(100, 0), `InnerX_in_Y0: {InnerX_in_Y0.CanvasPosition}`)

-- Nested X inside X: inner scrolls first, then at max passes to outer X.
wheelAt(InnerX2, -1)
assert(InnerX2.CanvasPosition == Vector2.new(100, 0) and OuterX2.CanvasPosition == Vector2.zero)
wheelAt(InnerX2, -1, nil, { [InnerX2] = Vector2.new(150, 0) })
assert(InnerX2.CanvasPosition == Vector2.new(150, 0) and OuterX2.CanvasPosition == Vector2.new(100, 0))

-- Nested Y inside X: Y at max passes to outer X; Y + Shift passes to outer X.
wheelAt(InnerY3, -1, nil, { [InnerY3] = Vector2.new(0, 200) })
assert(OuterX3.CanvasPosition == Vector2.new(100, 0), `InnerY3 at max -> OuterX3: {OuterX3.CanvasPosition}`)
wheelAt(InnerY3, -1, "LeftShift")
assert(InnerY3.CanvasPosition == Vector2.zero and OuterX3.CanvasPosition == Vector2.new(100, 0), `InnerY3 + Shift -> OuterX3: {OuterX3.CanvasPosition}`)

-- Sibling FrontX over BackY scrolls FrontX (BackY is not an ancestor), and at max does not pass to sibling BackY.
wheelAt(FrontX, -1)
assert(FrontX.CanvasPosition == Vector2.new(100, 0) and BackY.CanvasPosition == Vector2.zero)
wheelAt(FrontX, -1, nil, { [FrontX] = Vector2.new(150, 0) })
assert(FrontX.CanvasPosition == Vector2.new(150, 0) and BackY.CanvasPosition == Vector2.zero)

-- X spring matches Studio 0.747.0.7471481 measured frame trace (dt = 1/60: 8.161, 24.309, 41.289, ... -> 100).
Stop(X_Xonly)
X_Xonly.CanvasPosition = Vector2.zero
UpdateAll()
Dispatch({ type = "wheel", x = 120, y = 95, notches = -1 })
Step(1 / 60)
assert(math.abs(X_Xonly.CanvasPosition.X - 8.161087) < 0.05, `frame 1 X={X_Xonly.CanvasPosition.X}`)
Step(1 / 60)
assert(math.abs(X_Xonly.CanvasPosition.X - 24.309196) < 0.05, `frame 2 X={X_Xonly.CanvasPosition.X}`)
settle()
assert(X_Xonly.CanvasPosition == Vector2.new(100, 0))
"#,
    );
}


/// The TextBox keys of a 0.747 client (keys and typed text injected with VirtualInputManager into a focused
/// PlayerGui box; notes/interaction.md "TextBox keys"; the cases and the client's answers are generated from the
/// capture): each case sets Text, CursorPosition and SelectionStart, presses its keys or types its text, and reads
/// the box back. Single-line boxes only, so no font is needed.
#[test]
fn textbox_keys_match_a_client() {
    let (lua, engine) = start(900.0, 600.0);
    run(
        &lua,
        &engine,
        &format!(
            "{}{}",
            TEXTBOX_PRELUDE,
            r##"
Case("type X at 6", T, "hello world", 6, -1, { "X" }, "helloX world", 7, -1, true)
Case("type XY at 6", T, "hello world", 6, -1, { "XY" }, "helloXY world", 8, -1, true)
Case("type X over sel 1..6", T, "hello world", 6, 1, { "X" }, "X world", 2, -1, true)
Case("type X over sel 6..1 (cursor 1)", T, "hello world", 1, 6, { "X" }, "X world", 2, -1, true)
Case("key A at 6", T, "hello world", 6, -1, { { "A" } }, "hello world", 6, -1, true)
Case("key Space at 6", T, "hello world", 6, -1, { { "Space" } }, "hello world", 6, -1, true)
Case("key Shift+A at 6", T, "hello world", 6, -1, { { "A", shift = true } }, "hello world", 6, -1, true)
Case("Backspace at 6", T, "hello world", 6, -1, { { "Backspace" } }, "hell world", 5, -1, true)
Case("Backspace at 1", T, "hello world", 1, -1, { { "Backspace" } }, "hello world", 1, -1, true)
Case("Backspace sel 1..6", T, "hello world", 6, 1, { { "Backspace" } }, " world", 1, -1, true)
Case("Delete at 6", T, "hello world", 6, -1, { { "Delete" } }, "helloworld", 6, -1, true)
Case("Delete at 12", T, "hello world", 12, -1, { { "Delete" } }, "hello world", 12, -1, true)
Case("Delete sel 3..9", T, "hello world", 9, 3, { { "Delete" } }, "herld", 3, -1, true)
Case("Left at 6", T, "hello world", 6, -1, { { "Left" } }, "hello world", 5, -1, true)
Case("Left at 1", T, "hello world", 1, -1, { { "Left" } }, "hello world", 1, -1, true)
Case("Left sel 2..6 (cur 6)", T, "hello world", 6, 2, { { "Left" } }, "hello world", 2, -1, true)
Case("Left sel 6..2 (cur 2)", T, "hello world", 2, 6, { { "Left" } }, "hello world", 2, -1, true)
Case("Right at 6", T, "hello world", 6, -1, { { "Right" } }, "hello world", 7, -1, true)
Case("Right at 12", T, "hello world", 12, -1, { { "Right" } }, "hello world", 12, -1, true)
Case("Right sel 2..6 (cur 6)", T, "hello world", 6, 2, { { "Right" } }, "hello world", 6, -1, true)
Case("Right sel 6..2 (cur 2)", T, "hello world", 2, 6, { { "Right" } }, "hello world", 6, -1, true)
Case("Home at 6", T, "hello world", 6, -1, { { "Home" } }, "hello world", 1, -1, true)
Case("End at 6", T, "hello world", 6, -1, { { "End" } }, "hello world", 12, -1, true)
Case("Up at 6", T, "hello world", 6, -1, { { "Up" } }, "hello world", 6, -1, true)
Case("Down at 6", T, "hello world", 6, -1, { { "Down" } }, "hello world", 6, -1, true)
Case("Shift+Left at 6", T, "hello world", 6, -1, { { "Left", shift = true } }, "hello world", 5, 6, true)
Case("Shift+Left x2 at 6", T, "hello world", 6, -1, { { "Left", shift = true }, { "Left", shift = true } }, "hello world", 4, 6, true)
Case("Shift+Right at 6", T, "hello world", 6, -1, { { "Right", shift = true } }, "hello world", 7, 6, true)
Case("Shift+Right sel 3..6", T, "hello world", 6, 3, { { "Right", shift = true } }, "hello world", 7, 3, true)
Case("Shift+Left sel 3..6 x4", T, "hello world", 6, 3, { { "Left", shift = true }, { "Left", shift = true }, { "Left", shift = true }, { "Left", shift = true } }, "hello world", 2, 3, true)
Case("Shift+Home at 6", T, "hello world", 6, -1, { { "Home", shift = true } }, "hello world", 1, 6, true)
Case("Shift+End at 6", T, "hello world", 6, -1, { { "End", shift = true } }, "hello world", 12, 6, true)
Case("Ctrl+Left at 9", T, "hello world", 9, -1, { { "Left", ctrl = true } }, "hello world", 7, -1, true)
Case("Ctrl+Left at 7", T, "hello world", 7, -1, { { "Left", ctrl = true } }, "hello world", 1, -1, true)
Case("Ctrl+Left at 12", T, "hello world", 12, -1, { { "Left", ctrl = true } }, "hello world", 7, -1, true)
Case("Ctrl+Right at 1", T, "hello world", 1, -1, { { "Right", ctrl = true } }, "hello world", 7, -1, true)
Case("Ctrl+Right at 3", T, "hello world", 3, -1, { { "Right", ctrl = true } }, "hello world", 7, -1, true)
Case("Ctrl+Right at 6", T, "hello world", 6, -1, { { "Right", ctrl = true } }, "hello world", 7, -1, true)
Case("Ctrl+Right at 7", T, "hello world", 7, -1, { { "Right", ctrl = true } }, "hello world", 12, -1, true)
Case("Ctrl+Shift+Left at 12", T, "hello world", 12, -1, { { "Left", ctrl = true, shift = true } }, "hello world", 7, 12, true)
Case("Ctrl+Shift+Right at 1", T, "hello world", 1, -1, { { "Right", ctrl = true, shift = true } }, "hello world", 7, 1, true)
Case("Ctrl+Backspace at 12", T, "hello world", 12, -1, { { "Backspace", ctrl = true } }, "hello ", 7, -1, true)
Case("Ctrl+Backspace at 9", T, "hello world", 9, -1, { { "Backspace", ctrl = true } }, "hello rld", 7, -1, true)
Case("Ctrl+Backspace at 7", T, "hello world", 7, -1, { { "Backspace", ctrl = true } }, "world", 1, -1, true)
Case("Ctrl+Delete at 1", T, "hello world", 1, -1, { { "Delete", ctrl = true } }, " world", 1, -1, true)
Case("Ctrl+Delete at 6", T, "hello world", 6, -1, { { "Delete", ctrl = true } }, "hello", 6, -1, true)
Case("Ctrl+Delete at 3", T, "hello world", 3, -1, { { "Delete", ctrl = true } }, "he world", 3, -1, true)
Case("Ctrl+Home at 6", T, "hello world", 6, -1, { { "Home", ctrl = true } }, "hello world", 1, -1, true)
Case("Ctrl+End at 6", T, "hello world", 6, -1, { { "End", ctrl = true } }, "hello world", 12, -1, true)
Case("Ctrl+A at 6", T, "hello world", 6, -1, { { "A", ctrl = true } }, "hello world", 12, 1, true)
Case("Ctrl+A then Left", T, "hello world", 6, -1, { { "A", ctrl = true }, { "Left" } }, "hello world", 1, -1, true)
Case("Ctrl+A then Right", T, "hello world", 6, -1, { { "A", ctrl = true }, { "Right" } }, "hello world", 12, -1, true)
Case("punct Ctrl+Right at 1", T, "foo.bar  baz-qux", 1, -1, { { "Right", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Right at 4", T, "foo.bar  baz-qux", 4, -1, { { "Right", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Right at 5", T, "foo.bar  baz-qux", 5, -1, { { "Right", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Right at 8", T, "foo.bar  baz-qux", 8, -1, { { "Right", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Right at 12", T, "foo.bar  baz-qux", 12, -1, { { "Right", ctrl = true } }, "foo.bar  baz-qux", 17, -1, true)
Case("punct Ctrl+Left at 17", T, "foo.bar  baz-qux", 17, -1, { { "Left", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Left at 14", T, "foo.bar  baz-qux", 14, -1, { { "Left", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Left at 11", T, "foo.bar  baz-qux", 11, -1, { { "Left", ctrl = true } }, "foo.bar  baz-qux", 10, -1, true)
Case("punct Ctrl+Left at 8", T, "foo.bar  baz-qux", 8, -1, { { "Left", ctrl = true } }, "foo.bar  baz-qux", 1, -1, true)
Case("punct Ctrl+Backspace at 8", T, "foo.bar  baz-qux", 8, -1, { { "Backspace", ctrl = true } }, "  baz-qux", 1, -1, true)
Case("punct Ctrl+Backspace at 11", T, "foo.bar  baz-qux", 11, -1, { { "Backspace", ctrl = true } }, "foo.bar  az-qux", 10, -1, true)
Case("punct Ctrl+Delete at 4", T, "foo.bar  baz-qux", 4, -1, { { "Delete", ctrl = true } }, "foo  baz-qux", 4, -1, true)
Case("punct Ctrl+Delete at 8", T, "foo.bar  baz-qux", 8, -1, { { "Delete", ctrl = true } }, "foo.bar", 8, -1, true)
Case("utf8 Backspace at 4", T, "h\u{e9}llo w\u{f6}rld", 4, -1, { { "Backspace" } }, "hllo w\195\182rld", 2, -1, true)
Case("utf8 Delete at 2", T, "h\u{e9}llo w\u{f6}rld", 2, -1, { { "Delete" } }, "hllo w\195\182rld", 2, -1, true)
Case("utf8 Left at 4", T, "h\u{e9}llo w\u{f6}rld", 4, -1, { { "Left" } }, "h\195\169llo w\195\182rld", 2, -1, true)
Case("utf8 Right at 2", T, "h\u{e9}llo w\u{f6}rld", 2, -1, { { "Right" } }, "h\195\169llo w\195\182rld", 4, -1, true)
Case("utf8 Ctrl+Left at 15", T, "h\u{e9}llo w\u{f6}rld", 15, -1, { { "Left", ctrl = true } }, "h\195\169llo w\195\182rld", 8, -1, true)
Case("Tab at 6", T, "hello world", 6, -1, { { "Tab" } }, "hello world", 6, -1, true)
Case("Escape at 6", T, "hello world", 6, -1, { { "Escape" } }, "hello world", -1, -1, false)
Case("Insert then type", T, "hello world", 6, -1, { { "Insert" }, "X" }, "helloX world", 7, -1, true)
Case("type newline single-line", T, "hello world", 6, -1, { "\n" }, "hello\n world", 7, -1, true)
Case("type tab char", T, "hello world", 6, -1, { "\t" }, "hello\t world", 7, -1, true)
Case("Return single-line", T, "hello world", 6, -1, { { "Return" } }, "hello world", -1, -1, false)
Case("KeypadEnter single-line", T, "hello world", 6, -1, { { "KeypadEnter" } }, "hello world", -1, -1, false)
Case("Shift+Return single-line", T, "hello world", 6, -1, { { "Return", shift = true } }, "hello world", -1, -1, false)
Case("empty type a", E, "", 1, -1, { "a" }, "a", 2, -1, true)
Case("empty Backspace", E, "", 1, -1, { { "Backspace" } }, "", 1, -1, true)
Case("empty Left", E, "", 1, -1, { { "Left" } }, "", 1, -1, true)
Case("empty Return", E, "", 1, -1, { { "Return" } }, "", -1, -1, false)
Case("type CR", T, "hello world", 6, -1, { "\r" }, "hello\r world", 7, -1, true)
Case("type CRLF", T, "hello world", 6, -1, { "\r\n" }, "hello\r\n world", 8, -1, true)
Case("Shift+Left collapse 3", T, "hello world", 6, 3, { { "Right", shift = true }, { "Left", shift = true }, { "Left", shift = true }, { "Left", shift = true }, { "Left", shift = true }, { "Left", shift = true } }, "hello world", 2, 3, true)
Case("Up with sel", T, "hello world", 6, 3, { { "Up" } }, "hello world", 6, -1, true)
Case("Shift+Up at 6", T, "hello world", 6, -1, { { "Up", shift = true } }, "hello world", 6, 6, true)
Case("Shift+Down at 6", T, "hello world", 6, -1, { { "Down", shift = true } }, "hello world", 6, 6, true)
Case("Escape with sel", T, "hello world", 6, 3, { { "Escape" } }, "hello world", -1, -1, false)
T.TextEditable = false
Case("RO type X", T, "hello world", 6, -1, { "X" }, "hello world", 6, -1, true)
Case("RO Backspace", T, "hello world", 6, -1, { { "Backspace" } }, "hello world", 6, -1, true)
Case("RO Delete", T, "hello world", 6, -1, { { "Delete" } }, "hello world", 6, -1, true)
Case("RO Left", T, "hello world", 6, -1, { { "Left" } }, "hello world", 5, -1, true)
Case("RO Shift+Right", T, "hello world", 6, -1, { { "Right", shift = true } }, "hello world", 7, 6, true)
Case("RO Ctrl+A", T, "hello world", 6, -1, { { "A", ctrl = true } }, "hello world", 12, 1, true)
Case("RO Return", T, "hello world", 6, -1, { { "Return" } }, "hello world", -1, -1, false)
T.TextEditable = true
assert(#Failures == 0, table.concat(Failures, "\n"))
-- Escape releases the box as a click elsewhere does: FocusLost(false, the key) before UserInputService's
-- InputBegan (processed), whose InputEnded is no longer processed
local UIS = game:GetService("UserInputService")
local Log = {}
T.FocusLost:Connect(function(Enter, Input) table.insert(Log, `FocusLost {Enter} {Input and Input.KeyCode.Name}`) end)
UIS.InputBegan:Connect(function(Input, Processed) table.insert(Log, `began {Input.KeyCode.Name} {Processed}`) end)
UIS.InputEnded:Connect(function(Input, Processed) table.insert(Log, `ended {Input.KeyCode.Name} {Processed}`) end)
T:CaptureFocus()
Flush()
Press("Escape")
Flush()
local Joined = table.concat(Log, ",")
assert(Joined == "FocusLost false Escape,began Escape true,ended Escape false", Joined)
"##
        ),
    );
}

const TEXTBOX_PRELUDE: &str = r##"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local function Box(Name, Y, H, Size, MultiLine)
	local B = Instance.new("TextBox")
	B.Name = Name
	B.Position = UDim2.fromOffset(100, Y)
	B.Size = UDim2.fromOffset(600, H)
	B.Font = Enum.Font.SourceSans
	B.TextSize = Size
	B.TextXAlignment = Enum.TextXAlignment.Left
	B.TextYAlignment = if MultiLine then Enum.TextYAlignment.Top else Enum.TextYAlignment.Center
	B.ClearTextOnFocus = false
	B.MultiLine = MultiLine
	B.Text = ""
	B.Parent = Root
	return B
end
local T = Box("T", 100, 80, 48, false)
local M = Box("M", 250, 200, 32, true)
local E = Box("E", 480, 60, 32, false)
E.PlaceholderText = "ph"
UpdateAll()
local function Key(Name, Down)
	Dispatch({ type = "key", key = Name, down = Down })
end
local function Press(Name, Shift, Ctrl)
	if Shift then Key("LeftShift", true) end
	if Ctrl then Key("LeftControl", true) end
	Key(Name, true)
	Key(Name, false)
	if Ctrl then Key("LeftControl", false) end
	if Shift then Key("LeftShift", false) end
end
local Failures = {}
local function Case(Label, B, Text, Cursor, Selection, Steps, WantText, WantCursor, WantSelection, WantFocused)
	if not B:IsFocused() then B:CaptureFocus() end
	B.Text = Text
	B.CursorPosition = Cursor
	B.SelectionStart = Selection
	UpdateAll()
	for _, Step in Steps do
		if type(Step) == "string" then
			Dispatch({ type = "text", text = Step })
		else
			Press(Step[1], Step.shift, Step.ctrl)
		end
		UpdateAll()
	end
	Flush()
	local Got = string.format("%q %d %d %s", B.Text, B.CursorPosition, B.SelectionStart, tostring(B:IsFocused()))
	local Want = string.format("%q %d %d %s", WantText, WantCursor, WantSelection, tostring(WantFocused))
	if Got ~= Want then table.insert(Failures, `{Label}: {Got}, the client {Want}`) end
end
"##;

/// The wheel's gameProcessedEvent when nothing scrolls, measured in a 0.747 client (wheel notches injected with
/// VirtualInputManager over each object): an Active object or a ScrollingFrame with ScrollingEnabled under the cursor
/// makes it processed, whether that frame can move or not (Active or not); ScrollingEnabled = false does not.
#[test]
fn wheel_game_processed_matches_a_client() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
local function Cell(Name, Class, X, Y, Props)
	local O = Instance.new(Class)
	O.Name = Name
	O.Position = UDim2.fromOffset(X, Y)
	O.Size = UDim2.fromOffset(80, 80)
	for K, V in Props or {} do
		O[K] = V
	end
	O.Parent = Root
	return O
end
Cell("Plain", "Frame", 100, 100, { Active = false })
Cell("ActiveF", "Frame", 190, 100, { Active = true })
Cell("Btn", "TextButton", 280, 100)
Cell("BtnInactive", "TextButton", 370, 100, { Active = false })
Cell("Label", "TextLabel", 460, 100)
Cell("Box", "TextBox", 550, 100)
Cell("SFStuck", "ScrollingFrame", 640, 100, { CanvasSize = UDim2.fromOffset(0, 0) })
Cell("SFScroll", "ScrollingFrame", 100, 300, { CanvasSize = UDim2.fromOffset(0, 400) })
Cell("SFDisabled", "ScrollingFrame", 190, 300, { CanvasSize = UDim2.fromOffset(0, 400), ScrollingEnabled = false })
Cell("SFInactive", "ScrollingFrame", 280, 300, { CanvasSize = UDim2.fromOffset(0, 0), Active = false })
local AtEnd = Cell("SFAtEnd", "ScrollingFrame", 370, 300, { CanvasSize = UDim2.fromOffset(0, 400) })
local Under = Cell("SFUnder", "ScrollingFrame", 460, 300, { CanvasSize = UDim2.fromOffset(0, 0), Active = false })
local Over = Instance.new("Frame")
Over.Size = UDim2.fromOffset(40, 40)
Over.Active = true
Over.Parent = Under
UpdateAll()
AtEnd.CanvasPosition = Vector2.new(0, 10000)
UpdateAll()
local Processed
UIS.InputChanged:Connect(function(Input, P)
	if Input.UserInputType == Enum.UserInputType.MouseWheel then Processed = P end
end)
local Got = {}
for _, Spec in {
	{ "Empty", 20, 110 }, { "Plain", 140, 140 }, { "ActiveF", 230, 140 }, { "Btn", 320, 140 }, { "BtnInactive", 410, 140 },
	{ "Label", 500, 140 }, { "Box", 590, 140 }, { "SFStuck", 680, 140 }, { "SFScroll", 140, 340 }, { "SFDisabled", 230, 340 },
	{ "SFInactive", 320, 340 }, { "SFAtEnd", 410, 340 }, { "ActiveOver", 470, 310 }, { "SFUnder", 530, 370 },
} do
	Processed = nil
	Dispatch({ type = "move", x = Spec[2], y = Spec[3] })
	Dispatch({ type = "wheel", x = Spec[2], y = Spec[3], notches = -1 })
	Flush()
	table.insert(Got, `{Spec[1]} {Processed}`)
end
local Joined = table.concat(Got, ",")
local Client = "Empty false,Plain false,ActiveF true,Btn true,BtnInactive false,Label false,Box true,SFStuck true,SFScroll true,SFDisabled false,SFInactive true,SFAtEnd true,ActiveOver true,SFUnder true"
assert(Joined == Client, Joined)
"##,
    );
}

/// InputActions get only input the GUI did not process, measured in a 0.747 client: a key a sinking
/// ContextActionService bind takes, a click a GuiButton / TextBox / Active object takes and Return on the selected
/// button reach no action; a press that reached one is released wherever it ends.
#[test]
fn input_actions_get_only_unprocessed_input() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local CAS = game:GetService("ContextActionService")
local Log = {}
local Context = Instance.new("InputContext")
local function Action(Label, KeyCode)
	local A = Instance.new("InputAction")
	A.Name = Label
	local B = Instance.new("InputBinding")
	B.KeyCode = KeyCode
	B.Parent = A
	A.Parent = Context
	A.Pressed:Connect(function() table.insert(Log, Label .. ".Pressed") end)
	A.Released:Connect(function() table.insert(Log, Label .. ".Released") end)
end
Action("E", Enum.KeyCode.E)
Action("R", Enum.KeyCode.R)
Action("L", Enum.KeyCode.MouseLeftButton)
Action("Ret", Enum.KeyCode.Return)
Context.Parent = game:GetService("ReplicatedStorage")
CAS:BindAction("SinkE", function() return Enum.ContextActionResult.Sink end, false, Enum.KeyCode.E)
CAS:BindAction("PassR", function() return Enum.ContextActionResult.Pass end, false, Enum.KeyCode.R)
local function Key(Name)
	Dispatch({ type = "key", key = Name, down = true })
	Flush()
	Dispatch({ type = "key", key = Name, down = false })
	Flush()
end
local function Click(Label, X, Y, X2, Y2)
	table.insert(Log, Label)
	Dispatch({ type = "down", x = X, y = Y, button = 1 })
	Flush()
	Dispatch({ type = "up", x = X2 or X, y = Y2 or Y, button = 1 })
	Flush()
end
Key("E")
Key("R")
CAS:UnbindAction("SinkE")
Key("E")
local Gui = Instance.new("ScreenGui")
Gui.IgnoreGuiInset = true
local function Make(Class, Name, X, Props)
	local O = Instance.new(Class)
	O.Name = Name
	O.Position = UDim2.fromOffset(X, 100)
	O.Size = UDim2.fromOffset(100, 100)
	for K, V in Props or {} do
		O[K] = V
	end
	O.Parent = Gui
	return O
end
local Btn = Make("TextButton", "Btn", 100)
Make("TextButton", "BtnInactive", 220, { Active = false })
Make("Frame", "ActiveF", 340, { Active = true })
Make("Frame", "PlainF", 460, { Active = false })
local Box = Make("TextBox", "Box", 580, { ClearTextOnFocus = false })
Gui.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
UpdateAll()
Click("Btn", 150, 150)
Click("BtnInactive", 270, 150)
Click("ActiveF", 390, 150)
Click("PlainF", 510, 150)
Click("empty", 700, 400)
Click("Box", 630, 150)
Box:ReleaseFocus()
Click("empty then Btn", 700, 400, 150, 150)
table.insert(Log, "selected Return")
game:GetService("GuiService").SelectedObject = Btn
Flush()
Key("Return")
local Joined = table.concat(Log, ",")
local Client = "R.Pressed,R.Released,E.Pressed,E.Released,Btn,BtnInactive,ActiveF,PlainF,L.Pressed,L.Released,empty,L.Pressed,L.Released,Box,empty then Btn,L.Pressed,L.Released,selected Return"
assert(Joined == Client, Joined)
"##,
    );
}

/// Hit-testing skips what a 0.747 client culls (GetGuiObjectsAtPosition there, mouse input agreeing; the layout of
/// the capture): AutomaticSize objects whose centre is not strictly inside their clip (turned or not, not in a
/// scrolled ScrollingFrame; a text object keeps itself) and their own children (unless a layout places them or they
/// are turned; grandchildren stay), and turned objects whose unturned rect lies outside their clip.
#[test]
fn hit_testing_skips_what_a_client_culls() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local Root = Instance.new("ScreenGui", game:GetService("CoreGui"))
Root.IgnoreGuiInset = true
Root.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
local function Make(Class, Parent, Props)
	local O = Instance.new(Class)
	for K, V in Props do
		O[K] = V
	end
	O.Parent = Parent
	return O
end
local X = Enum.AutomaticSize.X
local C1 = Make("Frame", Root, { Name = "C1", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(200, 200), ClipsDescendants = true })
local A1 = Make("Frame", C1, { Name = "A1", Position = UDim2.fromOffset(-100, 20), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("TextButton", A1, { Name = "A1B", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local N1 = Make("Frame", C1, { Name = "N1", Position = UDim2.fromOffset(-100, 80), Size = UDim2.fromOffset(150, 40) })
Make("TextButton", N1, { Name = "N1B", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local A2 = Make("Frame", C1, { Name = "A2", Position = UDim2.fromOffset(20, 170), Size = UDim2.fromOffset(60, 60), AutomaticSize = Enum.AutomaticSize.Y })
Make("TextButton", A2, { Name = "A2B", Size = UDim2.fromOffset(60, 30), Text = "" })
local A3 = Make("Frame", C1, { Name = "A3", Position = UDim2.fromOffset(160, 20), Size = UDim2.fromOffset(30, 30), AutomaticSize = Enum.AutomaticSize.XY })
Make("TextButton", A3, { Name = "A3B", Size = UDim2.fromOffset(30, 30), Text = "" })
Make("TextButton", C1, { Name = "AT", Position = UDim2.fromOffset(-100, 140), Size = UDim2.fromOffset(150, 30), AutomaticSize = X, Text = "x" })
local AG = Make("Frame", C1, { Name = "AG", Position = UDim2.fromOffset(150, 150), Size = UDim2.fromOffset(150, 40), AutomaticSize = X, BackgroundTransparency = 1 })
Make("UIGridLayout", AG, { CellSize = UDim2.fromOffset(40, 40) })
Make("TextButton", AG, { Name = "AGB", Text = "" })
local C2 = Make("Frame", Root, { Name = "C2", Position = UDim2.fromOffset(400, 100), Size = UDim2.fromOffset(200, 200), ClipsDescendants = true })
Make("TextButton", C2, { Name = "R1", Position = UDim2.fromOffset(10, -30), Size = UDim2.fromOffset(180, 8), Rotation = 45, Text = "" })
Make("TextButton", C2, { Name = "R2", Position = UDim2.fromOffset(10, 150), Size = UDim2.fromOffset(180, 8), Rotation = 45, Text = "" })
local AR = Make("Frame", C2, { Name = "AR", Position = UDim2.fromOffset(-100, 100), Size = UDim2.fromOffset(150, 40), AutomaticSize = X, Rotation = 10 })
Make("TextButton", AR, { Name = "ARB", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local S = Make("ScrollingFrame", Root, { Name = "S", Position = UDim2.fromOffset(100, 350), Size = UDim2.fromOffset(200, 150), CanvasSize = UDim2.fromOffset(0, 600), ScrollBarThickness = 0 })
local AS = Make("Frame", S, { Name = "AS", Position = UDim2.fromOffset(-100, 80), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("TextButton", AS, { Name = "ASB", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
UpdateAll()
S.CanvasPosition = Vector2.new(0, 50)
UpdateAll()
local Got = {}
local function At(Label, PX, PY)
	local Names = {}
	for _, O in HitAt(PX, PY) do
		table.insert(Names, O.Name)
	end
	table.insert(Got, `{Label} [{table.concat(Names, ",")}]`)
end
At("A1B", 125, 140)
At("N1B", 125, 200)
At("A2B", 150, 285)
At("A3B", 275, 135)
At("AT", 125, 255)
At("AGB", 270, 270)
At("R1 in clip", 535, 109)
At("R1 above clip", 500, 74)
At("R2 in clip", 465, 219)
At("R2 below clip", 549, 303)
At("ARB", 425, 225)
At("ASB", 125, 400)
local Joined = table.concat(Got, "; ")
local Client = "A1B [C1]; N1B [N1B,N1,C1]; A2B [C1]; A3B [A3B,A3,C1]; AT [AT,C1]; AGB [AGB,C1]; R1 in clip [C2]; R1 above clip []; R2 in clip [R2,C2]; R2 below clip []; ARB [ARB,C2]; ASB [ASB,AS,S]"
assert(Joined == Client, Joined)
-- Which descendants a culled AutomaticSize object takes with it
Root:ClearAllChildren()
local function Clip(Name, PX, PY, Class)
	return Make(Class or "Frame", Root, { Name = Name, Position = UDim2.fromOffset(PX, PY), Size = UDim2.fromOffset(150, 150), ClipsDescendants = true })
end
local D1 = Clip("C1", 20, 20)
local AText = Make("TextLabel", D1, { Name = "AText", Position = UDim2.fromOffset(-100, 20), Size = UDim2.fromOffset(150, 40), AutomaticSize = X, Text = "t" })
Make("TextButton", AText, { Name = "ATextB", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local AGrand = Make("Frame", D1, { Name = "AGrand", Position = UDim2.fromOffset(-100, 80), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
local Mid = Make("Frame", AGrand, { Name = "Mid", Position = UDim2.fromOffset(90, 0), Size = UDim2.fromOffset(60, 40) })
Make("TextButton", Mid, { Name = "GrandB", Position = UDim2.fromOffset(10, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local D2 = Clip("C2", 200, 20)
local ACanvas = Make("CanvasGroup", D2, { Name = "ACanvas", Position = UDim2.fromOffset(-100, 20), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("UIGridLayout", ACanvas, { CellSize = UDim2.fromOffset(150, 40) })
Make("TextButton", ACanvas, { Name = "ACanvasB", Text = "" })
local AImg = Make("ImageButton", D2, { Name = "AImgBtn", Position = UDim2.fromOffset(-100, 80), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("Frame", AImg, { Name = "AImgChild", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40) })
local S0 = Make("ScrollingFrame", Root, { Name = "S0", Position = UDim2.fromOffset(380, 20), Size = UDim2.fromOffset(150, 150), CanvasSize = UDim2.fromOffset(0, 600), ScrollBarThickness = 0 })
local AS0 = Make("Frame", S0, { Name = "AS0", Position = UDim2.fromOffset(-100, 20), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("TextButton", AS0, { Name = "AS0B", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local AEdge = Make("Frame", Root, { Name = "AEdge", Position = UDim2.fromOffset(-100, 300), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("TextButton", AEdge, { Name = "AEdgeB", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
local D3 = Clip("C3", 560, 20)
local ATurnKid = Make("Frame", D3, { Name = "ATurnKid", Position = UDim2.fromOffset(-100, 20), Size = UDim2.fromOffset(150, 40), AutomaticSize = X })
Make("TextButton", ATurnKid, { Name = "TurnedB", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Rotation = 5, Text = "" })
local AR3 = Make("Frame", D3, { Name = "AR", Position = UDim2.fromOffset(-100, 80), Size = UDim2.fromOffset(150, 40), AutomaticSize = X, Rotation = 3 })
Make("TextButton", AR3, { Name = "ARB", Position = UDim2.fromOffset(100, 0), Size = UDim2.fromOffset(50, 40), Text = "" })
Make("Frame", D3, { Name = "TurnedInside", Position = UDim2.fromOffset(20, 125), Size = UDim2.fromOffset(60, 20), AutomaticSize = X, Rotation = 3 })
UpdateAll()
table.clear(Got)
At("ATextB", 45, 60)
At("AText", 25, 60)
At("GrandB", 45, 120)
At("ACanvasB", 200, 60)
At("AImgChild", 225, 120)
At("AS0B", 405, 60)
At("AEdgeB", 25, 320)
At("AEdge", 5, 320)
At("TurnedB", 585, 60)
At("ARB", 584.931, 122.617)
At("AR", 585, 120)
At("TurnedInside", 610, 155)
Joined = table.concat(Got, "; ")
Client = "ATextB [AText,C1]; AText [AText,C1]; GrandB [GrandB,C1]; ACanvasB [ACanvasB,C2]; AImgChild [C2]; AS0B [S0]; AEdgeB [AEdgeB,AEdge]; AEdge [AEdgeB,AEdge]; TurnedB [TurnedB,C3]; ARB [ARB,C3]; AR [ARB,C3]; TurnedInside [TurnedInside,C3]"
assert(Joined == Client, Joined)
"##,
    );
}

pub(super) fn start_with(width: f64, height: f64, mode: &str, device: Option<r_engine::client_profile::DeviceKind>) -> (Lua, Rc<Engine>) {
    start_on(mode, |held| {
        held.viewport = Some((width, height));
        held.kind = device;
    })
}

/// [`start_with`] on the device `set` makes of one without a top bar
pub(super) fn start_on(mode: &str, set: impl FnOnce(&mut r_engine::client_profile::Device)) -> (Lua, Rc<Engine>) {
    let mut options = crate::engine::options();
    options.profile.device.topbar_inset = None;
    options.profile.device.kind = None;
    set(&mut options.profile.device);
    options.mode = mode.to_string();
    start_options(options)
}

/// [`start_with`] for options of the caller's own
pub(super) fn start_options(options: r_engine::Options) -> (Lua, Rc<Engine>) {
    let engine = crate::engine::new_engine(options).expect("engine");
    let lua = Lua::new();
    crate::engine::start_for_test(&lua, &engine).expect("start");
    engine.state.borrow_mut().sched.set_main_thread(&lua.current_thread());
    (lua, engine)
}

/// UIDragDetector in a playing client (0.747, mouse drags injected with VirtualInputManager): DragStart before
/// InputBegan and the press processed; every move translates by the whole delta from the press; a GuiButton with a
/// detector is neither clicked nor activated (it is once the detector is disabled); Rotate turns by the angle the
/// mouse swept about the centre.
#[test]
fn drag_detector_in_play_mode_matches_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
local Log = {}
local function Make(Class, Props)
	local O = Instance.new(Class)
	for K, V in Props do
		O[K] = V
	end
	O.Parent = Root
	return O
end
local P = Make("Frame", { Name = "P", Position = UDim2.fromOffset(300, 200), Size = UDim2.fromOffset(100, 100) })
local D = Instance.new("UIDragDetector")
D.Parent = P
D.DragStart:Connect(function(At) table.insert(Log, `DragStart {At.X},{At.Y}`) end)
D.DragContinue:Connect(function(At) table.insert(Log, `DragContinue {At.X},{At.Y}`) end)
D.DragEnd:Connect(function(At) table.insert(Log, `DragEnd {At.X},{At.Y}`) end)
P.InputBegan:Connect(function(Input) if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, "P.InputBegan") end end)
UIS.InputBegan:Connect(function(Input, Processed) if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, `UIS.InputBegan {Processed}`) end end)
UIS.InputEnded:Connect(function(Input, Processed) if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, `UIS.InputEnded {Processed}`) end end)
local B = Make("TextButton", { Name = "B", Position = UDim2.fromOffset(100, 400), Size = UDim2.fromOffset(100, 60) })
local BD = Instance.new("UIDragDetector")
BD.Parent = B
BD.DragStart:Connect(function(At) table.insert(Log, `DragStart {At.X},{At.Y}`) end)
BD.DragContinue:Connect(function(At) table.insert(Log, `DragContinue {At.X},{At.Y}`) end)
BD.DragEnd:Connect(function(At) table.insert(Log, `DragEnd {At.X},{At.Y}`) end)
B.Activated:Connect(function() table.insert(Log, "B.Activated") end)
B.MouseButton1Click:Connect(function() table.insert(Log, "B.Click") end)
Root.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
UpdateAll()
local function Drag(Points)
	Dispatch({ type = "down", x = Points[1][1], y = Points[1][2], button = 1 })
	Flush()
	for I = 2, #Points do
		Dispatch({ type = "move", x = Points[I][1], y = Points[I][2] })
		StepDisplay(1 / 60)
		Flush()
		UpdateAll()
	end
	local Last = Points[#Points]
	Dispatch({ type = "up", x = Last[1], y = Last[2], button = 1 })
	Flush()
end
Drag({ { 350, 250 }, { 352, 250 }, { 380, 270 } })
assert(P.Position == UDim2.fromOffset(330, 220) and D.DragUDim2 == UDim2.fromOffset(30, 20), `{P.Position} {D.DragUDim2}`)
local Joined = table.concat(Log, ",")
assert(Joined == "DragStart 350,250,P.InputBegan,UIS.InputBegan true,DragContinue 352,250,DragContinue 380,270,DragEnd 380,270,UIS.InputEnded true", Joined)
table.clear(Log)
Drag({ { 150, 430 }, { 170, 440 } })
Drag({ { 170, 440 } })
assert(B.Position == UDim2.fromOffset(120, 410), tostring(B.Position))
BD.Enabled = false
Drag({ { 190, 450 } })
Joined = table.concat(Log, ",")
assert(Joined == "DragStart 150,430,UIS.InputBegan true,DragContinue 170,440,DragEnd 170,440,UIS.InputEnded true,DragStart 170,440,UIS.InputBegan true,DragEnd 170,440,UIS.InputEnded true,UIS.InputBegan true,B.Click,B.Activated,UIS.InputEnded true", Joined)
-- Rotate: pressed 40 px right of the centre, moved to 40 px below it
P.Position = UDim2.fromOffset(300, 200)
D.DragStyle = Enum.UIDragDetectorDragStyle.Rotate
UpdateAll()
Drag({ { 390, 250 }, { 350, 290 } })
assert(math.abs(P.Rotation - 90) < 1e-4 and math.abs(D.DragRotation - 90) < 1e-4 and P.Position == UDim2.fromOffset(300, 200), `{P.Rotation} {D.DragRotation}`)
"##,
    );
}

/// A UIDragDetector reports the pointer in its ScreenGui's space (measured, Studio 0.748, a playing client with Roblox's
/// top bar, presses sent with UserInputService:CreateVirtualInput): a button at offset (300, 200) pressed at its centre and dragged by (30, 20) reads, in a
/// ScreenGui that keeps the bar's inset, DragStart (360, 260) as its InputObject.Position, DragContinue and DragEnd (390,
/// 280), AbsolutePosition (300, 200); in one that ignores it, pressed at screen (360, 202): DragStart (360, 202), DragContinue
/// and DragEnd (390, 222), its InputObject.Position (360, 144), AbsolutePosition (300, 142). A finger reads the same.
#[test]
fn drag_detector_points_are_in_their_screen_guis_space() {
    for device in [None, Some(r_engine::client_profile::DeviceKind::Touch)] {
        let mut options = crate::engine::options();
        options.profile.device.viewport = Some((800.0, 600.0));
        options.profile.device.kind = device;
        options.profile.device.topbar_inset = Some(58.0);
        options.mode = "play".into();
        let engine = crate::engine::new_engine(options).expect("engine");
        let lua = Lua::new();
        engine_lua::start(&lua, &engine).expect("start");
        engine.state.borrow_mut().sched.set_main_thread(&lua.current_thread());
        run(
            &lua,
            &engine,
            r##"
local Log = {}
local function Make(Ignore)
	local Root = Instance.new("ScreenGui")
	Root.IgnoreGuiInset = Ignore
	local B = Instance.new("TextButton")
	B.Position = UDim2.fromOffset(300, 200)
	B.Size = UDim2.fromOffset(120, 120)
	B.Parent = Root
	local D = Instance.new("UIDragDetector")
	D.ResponseStyle = Enum.UIDragDetectorResponseStyle.CustomOffset
	D.Parent = B
	D.DragStart:Connect(function(At) table.insert(Log, `DragStart {At.X},{At.Y}`) end)
	D.DragContinue:Connect(function(At) table.insert(Log, `DragContinue {At.X},{At.Y}`) end)
	D.DragEnd:Connect(function(At) table.insert(Log, `DragEnd {At.X},{At.Y}`) end)
	B.InputBegan:Connect(function(Input) table.insert(Log, `InputBegan {Input.Position.X},{Input.Position.Y}`) end)
	Root.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
	UpdateAll()
	return Root, B
end
local function Drag(From, To)
	Dispatch({ type = "down", x = From[1], y = From[2], button = 1 })
	Flush()
	Dispatch({ type = "move", x = To[1], y = To[2] })
	StepDisplay(1 / 60)
	Flush()
	UpdateAll()
	Dispatch({ type = "up", x = To[1], y = To[2], button = 1 })
	Flush()
end
local Kept, KeptButton = Make(false)
Drag({ 360, 318 }, { 390, 338 })
table.insert(Log, `AbsolutePosition {KeptButton.AbsolutePosition.X},{KeptButton.AbsolutePosition.Y}`)
Kept:Destroy()
local Ignoring, IgnoringButton = Make(true)
Drag({ 360, 202 }, { 390, 222 })
table.insert(Log, `AbsolutePosition {IgnoringButton.AbsolutePosition.X},{IgnoringButton.AbsolutePosition.Y}`)
local Joined = table.concat(Log, ",")
assert(Joined == "DragStart 360,260,InputBegan 360,260,DragContinue 390,280,DragEnd 390,280,AbsolutePosition 300,200,"
	.. "DragStart 360,202,InputBegan 360,144,DragContinue 390,222,DragEnd 390,222,AbsolutePosition 300,142", Joined)
"##,
        );
    }
}

/// A touch device (a 0.747 touch client, touches injected with VirtualInputManager:SendTouchEvent): the
/// finger hovers only while it is down, its Touch input is both the hover and the press input, TouchStarted /
/// TouchMoved / TouchEnded follow InputBegan / InputChanged / InputEnded, a release fires MouseButton1Up, Activated,
/// MouseButton1Click in that order, a TextBox takes focus at the release.
#[test]
fn touch_input_matches_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
local Log = {}
local function Fmt(Input)
	return `{Input.UserInputType.Name} {Input.UserInputState.Name} {Input.Position.X},{Input.Position.Y}`
end
local function Watch(O)
	for _, S in { "MouseEnter", "MouseLeave", "MouseMoved" } do
		O[S]:Connect(function(X, Y) table.insert(Log, `{O.Name}.{S} {X},{Y}`) end)
	end
	for _, S in { "InputBegan", "InputChanged", "InputEnded" } do
		O[S]:Connect(function(Input) table.insert(Log, `{O.Name}.{S} {Fmt(Input)}`) end)
	end
	O:GetPropertyChangedSignal("GuiState"):Connect(function() table.insert(Log, `{O.Name}.GuiState={O.GuiState.Name}`) end)
end
local B = Instance.new("TextButton")
B.Name = "B"
B.Position = UDim2.fromOffset(100, 100)
B.Size = UDim2.fromOffset(200, 100)
B.Parent = Root
local F = Instance.new("Frame")
F.Name = "F"
F.Position = UDim2.fromOffset(400, 100)
F.Size = UDim2.fromOffset(200, 100)
F.Parent = Root
local TB = Instance.new("TextBox")
TB.Name = "TB"
TB.Position = UDim2.fromOffset(400, 300)
TB.Size = UDim2.fromOffset(200, 60)
TB.ClearTextOnFocus = false
TB.Parent = Root
Watch(B)
Watch(F)
for _, S in { "MouseButton1Down", "MouseButton1Up" } do
	B[S]:Connect(function(X, Y) table.insert(Log, `B.{S} {X},{Y}`) end)
end
B.MouseButton1Click:Connect(function() table.insert(Log, "B.MouseButton1Click") end)
B.Activated:Connect(function(Input) table.insert(Log, `B.Activated {Fmt(Input)}`) end)
TB.Focused:Connect(function() table.insert(Log, "TB.Focused") end)
for _, S in { "InputBegan", "InputChanged", "InputEnded", "TouchStarted", "TouchMoved", "TouchEnded" } do
	UIS[S]:Connect(function(Input, Processed) table.insert(Log, `UIS.{S} {Fmt(Input)} {Processed}`) end)
end
Root.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
UpdateAll()
local function Finger(Kind, X, Y)
	if Kind == "move" then
		Dispatch({ type = "move", x = X, y = Y })
		StepDisplay(1 / 60)
	else
		Dispatch({ type = Kind, x = X, y = Y, button = 1 })
	end
	Flush()
end
local Cases = {}
local function Case(Label, Steps)
	table.clear(Log)
	for _, Step in Steps do
		Finger(Step[1], Step[2], Step[3])
	end
	table.insert(Cases, Label .. ": " .. table.concat(Log, ", "))
end
Case("tap B", { { "move", 150, 150 }, { "down", 150, 150 }, { "up", 150, 150 } })
Case("press B, move in B", { { "down", 150, 150 }, { "move", 170, 160 }, { "up", 170, 160 } })
Case("press B, release on F", { { "move", 150, 150 }, { "down", 150, 150 }, { "move", 450, 150 }, { "up", 450, 150 } })
Case("press F, release on B", { { "move", 450, 150 }, { "down", 450, 150 }, { "move", 150, 150 }, { "up", 150, 150 } })
Case("tap TextBox", { { "move", 450, 330 }, { "down", 450, 330 }, { "up", 450, 330 } })
local Got = table.concat(Cases, "\n")
local Client = table.concat({
	"tap B: B.MouseButton1Down 150,150, B.MouseEnter 150,150, B.InputBegan Touch Begin 150,150, B.GuiState=Press, UIS.InputBegan Touch Begin 150,150 true, UIS.TouchStarted Touch Begin 150,150 true, B.MouseButton1Up 150,150, B.Activated Touch End 150,150, B.MouseButton1Click, B.MouseLeave 150,150, B.InputEnded Touch End 150,150, B.GuiState=Idle, UIS.InputEnded Touch End 150,150 true, UIS.TouchEnded Touch End 150,150 true",
	"press B, move in B: B.MouseButton1Down 150,150, B.MouseEnter 150,150, B.InputBegan Touch Begin 150,150, B.GuiState=Press, UIS.InputBegan Touch Begin 150,150 true, UIS.TouchStarted Touch Begin 150,150 true, B.MouseMoved 170,160, B.InputChanged Touch Change 170,160, UIS.InputChanged Touch Change 170,160 true, UIS.TouchMoved Touch Change 170,160 true, B.MouseButton1Up 170,160, B.Activated Touch End 170,160, B.MouseButton1Click, B.MouseLeave 170,160, B.InputEnded Touch End 170,160, B.GuiState=Idle, UIS.InputEnded Touch End 170,160 true, UIS.TouchEnded Touch End 170,160 true",
	"press B, release on F: B.MouseButton1Down 150,150, B.MouseEnter 150,150, B.InputBegan Touch Begin 150,150, B.GuiState=Press, UIS.InputBegan Touch Begin 150,150 true, UIS.TouchStarted Touch Begin 150,150 true, F.MouseMoved 450,150, B.MouseLeave 450,150, B.InputEnded Touch Change 450,150, B.GuiState=Idle, F.MouseEnter 450,150, F.InputBegan Touch Change 450,150, UIS.InputChanged Touch Change 450,150 false, UIS.TouchMoved Touch Change 450,150 false, F.MouseLeave 450,150, F.InputEnded Touch End 450,150, UIS.InputEnded Touch End 450,150 false, UIS.TouchEnded Touch End 450,150 false",
	"press F, release on B: F.MouseEnter 450,150, F.InputBegan Touch Begin 450,150, F.GuiState=Press, UIS.InputBegan Touch Begin 450,150 false, UIS.TouchStarted Touch Begin 450,150 false, B.MouseMoved 150,150, F.MouseLeave 150,150, F.InputEnded Touch Change 150,150, F.GuiState=Idle, B.MouseEnter 150,150, B.InputBegan Touch Change 150,150, UIS.InputChanged Touch Change 150,150 true, UIS.TouchMoved Touch Change 150,150 true, B.MouseButton1Up 150,150, B.MouseLeave 150,150, B.InputEnded Touch End 150,150, UIS.InputEnded Touch End 150,150 true, UIS.TouchEnded Touch End 150,150 true",
	"tap TextBox: UIS.InputBegan Touch Begin 450,330 true, UIS.TouchStarted Touch Begin 450,330 true, TB.Focused, UIS.InputEnded Touch End 450,330 true, UIS.TouchEnded Touch End 450,330 true",
}, "\n")
assert(Got == Client, Got)
"##,
    );
}

/// A connected gamepad's button in a 0.747 client (VirtualInputManager:HandleGamepadButtonInput): the InputObject is
/// Gamepad1's, Position (0, 0, 1) and Delta (0, 0, 1) going down, (0, 0, 0) and (0, 0, -1) coming up.
#[test]
fn gamepad_buttons_carry_the_clients_positions() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Log = {}
local function Fmt(Input) return `{Input.UserInputType.Name} {Input.KeyCode.Name} {Input.UserInputState.Name} {Input.Position} {Input.Delta}` end
UIS.InputBegan:Connect(function(Input) table.insert(Log, Fmt(Input)) end)
UIS.InputEnded:Connect(function(Input) table.insert(Log, Fmt(Input)) end)
Dispatch({ type = "move", x = 300, y = 200 })
Dispatch({ type = "key", key = "ButtonA", down = true })
Dispatch({ type = "key", key = "ButtonA", down = false })
TakeInput()
Flush()
local Joined = table.concat(Log, "; ")
assert(string.find(Joined, "Gamepad1 ButtonA Begin 0, 0, 1 0, 0, 1; Gamepad1 ButtonA End 0, 0, 0 0, 0, -1", 1, true), Joined)
"##,
    );
}

/// A keyboard key in a 0.747 client with the 58 px top bar (data/studio/play/input/keyboard.json): before any pointer
/// input placed the mouse, the key's Position is (0, 0, 0), not the inset above it; once the mouse is placed it is the
/// mouse's in GUI space (as mouse-buttons' (400, 300) reads (400, 242)). After the pointer left the viewport it is its last
/// position still, as GetMouseLocation reads (r-interface's own rule: not measured in a client).
#[test]
fn keys_before_the_mouse_is_placed_sit_at_the_origin() {
    let mut options = crate::engine::options();
    options.profile.device.viewport = Some((800.0, 600.0));
    options.profile.device.topbar_inset = Some(58.0);
    options.mode = "play".into();
    let engine = crate::engine::new_engine(options).expect("engine");
    let lua = Lua::new();
    crate::engine::start_for_test(&lua, &engine).expect("start");
    engine.state.borrow_mut().sched.set_main_thread(&lua.current_thread());
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Log = {}
local function Fmt(Input) return `{Input.UserInputType.Name} {Input.KeyCode.Name} {Input.UserInputState.Name} {Input.Position}` end
UIS.InputBegan:Connect(function(Input) if Input.UserInputType == Enum.UserInputType.Keyboard then table.insert(Log, Fmt(Input)) end end)
UIS.InputEnded:Connect(function(Input) if Input.UserInputType == Enum.UserInputType.Keyboard then table.insert(Log, Fmt(Input)) end end)
Dispatch({ type = "key", key = "Q", down = true })
Dispatch({ type = "key", key = "Q", down = false })
TakeInput()
Flush()
Dispatch({ type = "move", x = 200, y = 150 })
TakeInput()
Dispatch({ type = "key", key = "K", down = true })
TakeInput()
Flush()
Dispatch({ type = "key", key = "K", down = false })
TakeInput()
Dispatch({ type = "leave" })
Dispatch({ type = "key", key = "P", down = true })
TakeInput()
Flush()
local Joined = table.concat(Log, "; ")
assert(Joined == "Keyboard Q Begin 0, 0, 0; Keyboard Q End 0, 0, 0; Keyboard K Begin 200, 92, 0; Keyboard K End 200, 92, 0; Keyboard P Begin 200, 92, 0", Joined)
"##,
    );
}

/// A left click in a 0.747 client with the 58 px top bar (data/studio/play/input/mouse-buttons.json): the first press's Delta
/// counts from the screen's corner, so a press at (400, 300) reads Position (400, 242) and Delta (400, 300); its release at
/// the same point reads Delta 0. The second press checks r-interface's own rule, not client parity (a client's later press
/// was not measured): it counts from the last point.
#[test]
fn a_first_click_counts_its_delta_from_the_screens_corner() {
    let mut options = crate::engine::options();
    options.profile.device.viewport = Some((800.0, 600.0));
    options.profile.device.topbar_inset = Some(58.0);
    options.mode = "play".into();
    let engine = crate::engine::new_engine(options).expect("engine");
    let lua = Lua::new();
    crate::engine::start_for_test(&lua, &engine).expect("start");
    engine.state.borrow_mut().sched.set_main_thread(&lua.current_thread());
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Log = {}
local function Fmt(Input) return `{Input.UserInputState.Name} {Input.Position} {Input.Delta}` end
UIS.InputBegan:Connect(function(Input) if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, Fmt(Input)) end end)
UIS.InputEnded:Connect(function(Input) if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, Fmt(Input)) end end)
Dispatch({ type = "move", x = 400, y = 300 })
Dispatch({ type = "down", x = 400, y = 300 })
Dispatch({ type = "up", x = 400, y = 300 })
TakeInput()
Flush()
Dispatch({ type = "move", x = 450, y = 320 })
Dispatch({ type = "down", x = 450, y = 320 })
TakeInput()
Flush()
local Joined = table.concat(Log, "; ")
assert(Joined == "Begin 400, 242, 0 400, 300, 0; End 400, 242, 0 0, 0, 0; Begin 450, 262, 0 50, 20, 0", Joined)
"##,
    );
}

/// Gamepad navigation as a 0.747 client moves the selection (a keyboard-and-mouse client with a gamepad connected
/// by VirtualInputManager; notes/interaction.md "Gamepad selection"): the D-pad, arrow keys and WASD walk a 3 x 3
/// grid of buttons, a press with nothing beyond stays, SelectionLost / SelectionGained carry the direction,
/// SelectionChanged reaches the ScreenGui, ButtonSelect clears the selection and then selects the top-left button,
/// and each press's gameProcessed going down and up is the client's.
#[test]
fn gamepad_navigation_walks_a_grid_like_a_client() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
local Log = {}
local Gui = Instance.new("ScreenGui")
Gui.IgnoreGuiInset = true
local B = {}
for Row = 0, 2 do
	for Col = 0, 2 do
		local Button = Instance.new("TextButton")
		Button.Name = "B" .. Row .. Col
		Button.Position = UDim2.fromOffset(100 + Col * 200, 100 + Row * 120)
		Button.Size = UDim2.fromOffset(150, 60)
		Button.Parent = Gui
		B[Button.Name] = Button
		Button.SelectionGained:Connect(function(Way) table.insert(Log, Button.Name .. ".Gained " .. Way.Name) end)
		Button.SelectionLost:Connect(function(Way) table.insert(Log, Button.Name .. ".Lost " .. Way.Name) end)
	end
end
Gui.SelectionChanged:Connect(function(Me, Previous, New)
	table.insert(Log, `Gui.Changed {Me} {Previous and Previous.Name or "nil"} {New and New.Name or "nil"}`)
end)
UIS.InputBegan:Connect(function(Input, Processed) table.insert(Log, `+{Input.KeyCode.Name} {Processed}`) end)
UIS.InputEnded:Connect(function(Input, Processed) table.insert(Log, `-{Input.KeyCode.Name} {Processed}`) end)
Gui.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
UpdateAll()
local Steps = {}
local function Key(Name)
	table.clear(Log)
	Dispatch({ type = "key", key = Name, down = true })
	TakeInput()
	Flush()
	Dispatch({ type = "key", key = Name, down = false })
	TakeInput()
	Flush()
	local Selected = GuiService.SelectedObject
	table.insert(Steps, `{Name}>{Selected and Selected.Name or "nil"}`)
	return table.concat(Log, ", ")
end
local Before = Key("DPadDown")
assert(Before == "+DPadDown false, -DPadDown false", Before)
GuiService.SelectedObject = B.B11
Flush()
local Moved = Key("DPadDown")
assert(Moved == "B11.Lost Down, B21.Gained Down, Gui.Changed false B11 B21, +DPadDown true, -DPadDown true", Moved)
for _, Name in { "DPadRight", "DPadUp", "DPadUp", "DPadUp", "DPadLeft", "DPadLeft", "DPadLeft" } do
	Key(Name)
end
local Arrow = Key("Down")
assert(Arrow == "B00.Lost Down, B10.Gained Down, Gui.Changed false B00 B10, +Down true, -Down false", Arrow)
local Right = Key("Right")
-- (Right's release is the game's: P6 read it processed in a place whose default player scripts bind the arrow keys;
-- R100-NAV p6kd, the same case in a place without them: unprocessed, like Down's)
assert(Right == "B10.Lost Right, B11.Gained Right, Gui.Changed false B10 B11, +Right true, -Right false", Right)
Key("W")
Key("A")
local Cleared = Key("ButtonSelect")
assert(Cleared == "B00.Lost None, Gui.Changed false B00 nil, +ButtonSelect true, -ButtonSelect false", Cleared)
local Picked = Key("ButtonSelect")
assert(Picked == "B00.Gained None, Gui.Changed false nil B00, +ButtonSelect true, -ButtonSelect false", Picked)
local Client = "DPadDown>nil,DPadDown>B21,DPadRight>B22,DPadUp>B12,DPadUp>B02,DPadUp>B02,DPadLeft>B01,DPadLeft>B00,DPadLeft>B00,Down>B10,Right>B11,W>B01,A>B00,ButtonSelect>nil,ButtonSelect>B00"
assert(table.concat(Steps, ",") == Client, table.concat(Steps, ","))
-- holding a key does not repeat
GuiService.SelectedObject = B.B00
Flush()
Dispatch({ type = "key", key = "DPadDown", down = true })
Dispatch({ type = "key", key = "DPadDown", down = true })
Dispatch({ type = "key", key = "DPadDown", down = false })
TakeInput()
Flush()
assert(GuiService.SelectedObject == B.B10, GuiService.SelectedObject.Name)
-- GuiNavigationEnabled false: no move, nothing processed; AutoSelectGuiEnabled false: ButtonSelect does nothing
-- (both read true until written, as on a client, and read what was written)
assert(GuiService.GuiNavigationEnabled == true and GuiService.AutoSelectGuiEnabled == true, "navigation defaults")
GuiService.GuiNavigationEnabled = false
assert(GuiService.GuiNavigationEnabled == false, "GuiNavigationEnabled written")
local Off = Key("DPadDown")
assert(Off == "+DPadDown false, -DPadDown false" and GuiService.SelectedObject == B.B10, Off)
GuiService.GuiNavigationEnabled = true
GuiService.AutoSelectGuiEnabled = false
assert(GuiService.GuiNavigationEnabled == true and GuiService.AutoSelectGuiEnabled == false, "AutoSelectGuiEnabled written")
local NoAuto = Key("ButtonSelect")
assert(NoAuto == "+ButtonSelect false, -ButtonSelect false" and GuiService.SelectedObject == B.B10, NoAuto)
"##,
    );
}

/// What a press can reach and which object wins, as a 0.747 client decides (notes/interaction.md "Gamepad
/// selection"; each check is the client's answer): equal gaps (nearer the centre line, then left or top),
/// NextSelection overrides (only to something selectable), SelectionGroup Escape / Stop, the objects a press skips,
/// the selection a frame drops, ButtonSelect's pick and ButtonA on a selected Frame.
#[test]
fn gamepad_navigation_rules_match_a_client() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
local PlayerGui = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
local Gui = Instance.new("ScreenGui")
Gui.IgnoreGuiInset = true
Gui.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
Gui.Parent = PlayerGui
local function Make(Class, Name, X, Y, W, H, Parent, Props)
	local O = Instance.new(Class)
	O.Name = Name
	O.Position = UDim2.fromOffset(X, Y)
	O.Size = UDim2.fromOffset(W, H)
	for K, V in Props or {} do
		O[K] = V
	end
	O.Parent = Parent or Gui
	return O
end
local function Btn(Name, X, Y, W, H, Parent, Props) return Make("TextButton", Name, X, Y, W, H, Parent, Props) end
local function Clear()
	GuiService.SelectedObject = nil
	for _, Child in Gui:GetChildren() do
		Child:Destroy()
	end
	Flush()
end
local function Nav(From, Key)
	UpdateAll()
	GuiService.SelectedObject = From
	Flush()
	Dispatch({ type = "key", key = Key, down = true })
	Dispatch({ type = "key", key = Key, down = false })
	TakeInput()
	Flush()
	local Selected = GuiService.SelectedObject
	return Selected and Selected.Name or "nil"
end
local function Check(Label, Answer, Client)
	assert(Answer == Client, `{Label}: {Answer}, client {Client}`)
end
-- ties in the band
local A = Btn("A", 300, 100, 200, 40)
Btn("P", 300, 200, 60, 40)
Btn("Q", 440, 200, 60, 40)
Check("tie", Nav(A, "DPadDown"), "P")
Clear()
A = Btn("A", 300, 100, 200, 40)
Btn("Q", 440, 200, 60, 40)
Btn("P", 300, 200, 60, 40)
Check("tie made the other way", Nav(A, "DPadDown"), "P")
Clear()
A = Btn("A", 300, 100, 200, 40)
Btn("P", 300, 200, 60, 40)
Btn("Q", 380, 200, 60, 40)
Check("tie nearer the centre", Nav(A, "DPadDown"), "Q")
Clear()
A = Btn("A", 300, 300, 40, 200)
Btn("P", 100, 300, 40, 60)
Btn("Q", 100, 440, 40, 60)
Check("horizontal tie", Nav(A, "DPadLeft"), "P")
Clear()
-- overrides
A = Btn("A", 300, 250, 100, 40)
local Near = Btn("Near", 300, 320, 100, 40)
local Far = Btn("Far", 600, 20, 60, 30)
local Hidden = Btn("Hidden", 50, 500, 60, 30, nil, { Visible = false })
local Label = Make("TextLabel", "Lbl", 50, 400, 60, 30)
local Unselectable = Btn("Unsel", 600, 500, 60, 30, nil, { Selectable = false })
A.NextSelectionDown = Far
Check("NextSelectionDown far", Nav(A, "DPadDown"), "Far")
A.NextSelectionDown = Hidden
Check("NextSelectionDown hidden", Nav(A, "DPadDown"), "Near")
A.NextSelectionDown = Label
Check("NextSelectionDown label", Nav(A, "DPadDown"), "Near")
A.NextSelectionDown = Unselectable
Check("NextSelectionDown unselectable", Nav(A, "DPadDown"), "Near")
A.NextSelectionDown = nil
A.NextSelectionUp = Near
Check("NextSelectionUp below", Nav(A, "DPadUp"), "Near")
A.NextSelectionLeft = A
Check("NextSelectionLeft itself", Nav(A, "DPadLeft"), "A")
Clear()
-- groups
local Box = Make("Frame", "Box", 200, 100, 300, 400, nil, { SelectionGroup = true })
A = Btn("A", 10, 10, 100, 40, Box)
Btn("In", 10, 340, 100, 40, Box)
Btn("Out", 200, 170, 100, 40)
Btn("OutR", 520, 110, 60, 40)
Check("group escape down", Nav(A, "DPadDown"), "In")
Check("group escape right", Nav(A, "DPadRight"), "OutR")
Box.SelectionBehaviorDown = Enum.SelectionBehavior.Stop
Box.SelectionBehaviorRight = Enum.SelectionBehavior.Stop
Check("group stop down", Nav(A, "DPadDown"), "In")
Check("group stop right", Nav(A, "DPadRight"), "A")
Box.SelectionGroup = false
Check("no group", Nav(A, "DPadDown"), "Out")
Clear()
-- what a press skips
A = Btn("A", 350, 50, 100, 40)
local function Only(Label, Client, Build)
	local Built = Build()
	Check(Label, Nav(A, "DPadDown"), Client)
	Built:Destroy()
end
Only("plain", "X", function() return Btn("X", 350, 300, 100, 40) end)
Only("Visible false", "A", function() return Btn("X", 350, 300, 100, 40, nil, { Visible = false }) end)
Only("Selectable false", "A", function() return Btn("X", 350, 300, 100, 40, nil, { Selectable = false }) end)
Only("Active false", "X", function() return Btn("X", 350, 300, 100, 40, nil, { Active = false }) end)
Only("Interactable false", "A", function() return Btn("X", 350, 300, 100, 40, nil, { Interactable = false }) end)
Only("Selectable Frame", "X", function() return Make("Frame", "X", 350, 300, 100, 40, nil, { Selectable = true }) end)
Only("partly off screen", "X", function() return Btn("X", 350, 580, 100, 40) end)
Only("off screen", "A", function() return Btn("X", 350, 620, 100, 40) end)
Only("clipped out", "A", function()
	local F = Make("Frame", "F", 350, 300, 100, 40, nil, { ClipsDescendants = true })
	Btn("X", 0, 60, 100, 40, F)
	return F
end)
Only("half clipped", "X", function()
	local F = Make("Frame", "F", 350, 300, 100, 40, nil, { ClipsDescendants = true })
	Btn("X", 0, 20, 100, 40, F)
	return F
end)
-- a ScrollingFrame's buttons past its window stay reachable, and nothing scrolls
local SF = Make("ScrollingFrame", "SF", 100, 100, 200, 200, nil, { CanvasSize = UDim2.fromOffset(200, 1000), ScrollBarThickness = 8 })
local Items = {}
for Index = 1, 20 do
	Items[Index] = Btn("I" .. Index, 10, (Index - 1) * 50, 150, 40, SF)
end
UpdateAll()
GuiService.SelectedObject = Items[1]
Flush()
local Trace = {}
for _ = 1, 8 do
	Dispatch({ type = "key", key = "DPadDown", down = true })
	Dispatch({ type = "key", key = "DPadDown", down = false })
	TakeInput()
	Flush()
	UpdateAll()
	StepDisplay(1 / 60)
	table.insert(Trace, GuiService.SelectedObject.Name .. ":" .. SF.CanvasPosition.Y)
end
Check("scrolling frame walk", table.concat(Trace, " "), "I2:0 I3:0 I4:0 I5:0 I6:0 I7:0 I8:0 I9:0")
SF:Destroy()
local function Covered(Label, Client, Cover)
	local X = Btn("X", 350, 300, 100, 40)
	local C = Cover()
	Check(Label, Nav(A, "DPadDown"), Client)
	X:Destroy()
	C:Destroy()
end
Covered("under a button", "A", function() return Btn("Cv", 340, 290, 120, 60, nil, { ZIndex = 5, Selectable = false }) end)
Covered("centre under a button", "A", function() return Btn("Cv", 395, 315, 10, 10, nil, { ZIndex = 5, Selectable = false }) end)
Covered("button beside the centre", "X", function() return Btn("Cv", 340, 290, 50, 60, nil, { ZIndex = 5, Selectable = false }) end)
Covered("button below it", "X", function() return Btn("Cv", 340, 290, 120, 60, nil, { ZIndex = 0, Selectable = false }) end)
Covered("under an Active Frame", "X", function() return Make("Frame", "Cv", 340, 290, 120, 60, nil, { ZIndex = 5, Active = true }) end)
-- the selection a change drops (P6's nav_rules waited two frames after the selection, then changed it; U04: the first change of
-- the selected object in a frame after it was selected sets the check off, and with nothing else to move to it goes to nil)
local function Dropped(Change, Undo)
	GuiService.SelectedObject = A
	Flush()
	StepDisplay(1 / 60)
	Change()
	UpdateAll()
	StepDisplay(1 / 60)
	Flush()
	local Selected = GuiService.SelectedObject
	Undo()
	UpdateAll()
	return Selected and Selected.Name or "nil"
end
Check("made invisible", Dropped(function() A.Visible = false end, function() A.Visible = true end), "nil")
-- (documented, GuiObject.Selectable: "setting this to false when a GUI is selected will not deselect it nor change the value of the
-- GuiService.SelectedObject property")
Check("made unselectable", Dropped(function() A.Selectable = false end, function() A.Selectable = true end), "A")
Check("moved off screen", Dropped(function() A.Position = UDim2.fromOffset(350, 700) end, function() A.Position = UDim2.fromOffset(350, 50) end), "nil")
Check("made inactive", Dropped(function() A.Active = false end, function() A.Active = true end), "A")
local L = Make("TextLabel", "L", 10, 10, 50, 20)
-- (a TextLabel selected from A: its own GuiState's change sets the check off, and the selection goes to the nearest selectable
-- object, A; U04 select_invalid "from S: a TextLabel", two sessions)
Check("a TextLabel", Dropped(function() GuiService.SelectedObject = L end, function() end), "A")
L:Destroy()
Clear()
-- ButtonSelect's pick
local function Auto(Label, Client, Build)
	Clear()
	Build()
	UpdateAll()
	Dispatch({ type = "key", key = "ButtonSelect", down = true })
	Dispatch({ type = "key", key = "ButtonSelect", down = false })
	TakeInput()
	Flush()
	local Selected = GuiService.SelectedObject
	Check(Label, Selected and Selected.Name or "nil", Client)
end
Auto("grid", "B00", function()
	for Row = 2, 0, -1 do
		for Col = 2, 0, -1 do
			Btn("B" .. Row .. Col, 100 + Col * 200, 100 + Row * 120, 150, 60)
		end
	end
end)
Auto("top first", "Rr", function() Btn("L", 20, 500, 60, 30) Btn("Rr", 700, 20, 60, 30) end)
Auto("ZIndex", "Z", function() Btn("T", 20, 20, 60, 30) Btn("Z", 600, 500, 60, 30, nil, { ZIndex = 3 }) end)
Auto("SelectionOrder over ZIndex", "S", function() Btn("S", 600, 500, 60, 30, nil, { SelectionOrder = -1 }) Btn("Z", 20, 20, 60, 30, nil, { ZIndex = 5 }) end)
Auto("ZIndex path", "Plain", function()
	local F = Make("Frame", "F", 500, 400, 200, 100)
	Btn("Zc", 0, 0, 60, 30, F, { ZIndex = 5 })
	Btn("Plain", 20, 20, 60, 30, nil, { ZIndex = 2 })
end)
Auto("left first", "Left", function() Btn("Right", 600, 100, 60, 30) Btn("Left", 100, 100, 60, 30) end)
Auto("nothing selectable", "nil", function() Make("TextLabel", "L", 10, 10, 50, 20) end)
-- ButtonA on a selected Frame: nothing happens, both processed
Clear()
local F = Make("Frame", "F", 600, 100, 100, 40, nil, { Selectable = true })
local Flags = {}
local Began = UIS.InputBegan:Connect(function(Input, Processed) table.insert(Flags, `+{Input.KeyCode.Name} {Processed}`) end)
local Ended = UIS.InputEnded:Connect(function(Input, Processed) table.insert(Flags, `-{Input.KeyCode.Name} {Processed}`) end)
UpdateAll()
GuiService.SelectedObject = F
Flush()
for _, Key in { "ButtonA", "Return", "ButtonB" } do
	Dispatch({ type = "key", key = Key, down = true })
	Dispatch({ type = "key", key = Key, down = false })
	TakeInput()
	Flush()
end
Began:Disconnect()
Ended:Disconnect()
local Joined = table.concat(Flags, ", ")
assert(Joined == "+ButtonA true, -ButtonA true, +Return false, -Return false, +ButtonB false, -ButtonB false", Joined)
"##,
    );
}

/// The touch scene of the P6b captures (a 0.747 touch client, two fingers through VirtualInputManager:SendTouchEvent):
/// buttons B and B2, a Frame F, a TextBox TB, every event logged with its touch's InputObject (t1, t2, ... per case).
const TWO_FINGER_SCENE: &str = r##"
local UIS = game:GetService("UserInputService")
local Players = game:GetService("Players")
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
Root.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
local Log = {}
local Ids, NextId = {}, 0
local function Fmt(V)
	local K = typeof(V)
	if K == "Vector3" then
		return string.format("(%g,%g,%g)", V.X, V.Y, V.Z)
	elseif K == "number" then
		return string.format("%g", V)
	elseif K == "table" then
		local Parts = {}
		for _, X in V do
			table.insert(Parts, Fmt(X))
		end
		return "[" .. table.concat(Parts, ",") .. "]"
	elseif K == "Instance" and V:IsA("InputObject") then
		if not Ids[V] then
			NextId += 1
			Ids[V] = "t" .. NextId
		end
		return string.format("%s[%s %s %s d=%s]", Ids[V], V.UserInputType.Name, V.UserInputState.Name, Fmt(V.Position), Fmt(V.Delta))
	end
	return tostring(V)
end
local function Make(Class, Name, X, Y, W, H)
	local O = Instance.new(Class)
	O.Name = Name
	O.Position = UDim2.fromOffset(X, Y)
	O.Size = UDim2.fromOffset(W, H)
	O.Parent = Root
	return O
end
local B = Make("TextButton", "B", 100, 100, 200, 100)
local F = Make("Frame", "F", 400, 100, 200, 100)
local TB = Make("TextBox", "TB", 400, 300, 200, 60)
TB.ClearTextOnFocus = false
TB.Text = "abc"
local B2 = Make("TextButton", "B2", 400, 420, 200, 100)
for _, O in { B, F, TB, B2 } do
	for _, S in { "MouseEnter", "MouseLeave", "MouseMoved" } do
		O[S]:Connect(function(...) table.insert(Log, O.Name .. "." .. S .. " " .. Fmt({ ... })) end)
	end
	for _, S in { "InputBegan", "InputChanged", "InputEnded" } do
		O[S]:Connect(function(Input) table.insert(Log, O.Name .. "." .. S .. " " .. Fmt(Input)) end)
	end
	O:GetPropertyChangedSignal("GuiState"):Connect(function() table.insert(Log, O.Name .. ".GuiState=" .. O.GuiState.Name) end)
end
for _, O in { B, B2 } do
	for _, S in { "MouseButton1Down", "MouseButton1Up", "MouseButton1Click" } do
		O[S]:Connect(function(...) table.insert(Log, O.Name .. "." .. S .. " " .. Fmt({ ... })) end)
	end
	O.Activated:Connect(function(Input, Count) table.insert(Log, O.Name .. ".Activated " .. Fmt(Input) .. " " .. tostring(Count)) end)
end
TB.Focused:Connect(function() table.insert(Log, "TB.Focused") end)
TB.FocusLost:Connect(function(Enter, Input) table.insert(Log, "TB.FocusLost " .. tostring(Enter) .. " " .. Fmt(Input)) end)
for _, S in { "InputBegan", "InputChanged", "InputEnded", "TouchStarted", "TouchMoved", "TouchEnded" } do
	UIS[S]:Connect(function(Input, Processed) table.insert(Log, "UIS." .. S .. " " .. Fmt(Input) .. " gp=" .. tostring(Processed)) end)
end
Root.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
local Mouse = Players.LocalPlayer:GetMouse()
for _, S in { "Button1Down", "Button1Up", "Move" } do
	Mouse[S]:Connect(function() table.insert(Log, "Mouse." .. S .. " " .. Mouse.X .. "," .. Mouse.Y) end)
end
UpdateAll()
local function Frames(N)
	for _ = 1, N do
		StepDisplay(1 / 60)
	end
	Flush()
end
local BEGIN, CHANGE, FINISH = "down", "move", "up"
local function Touch(Id, Kind, X, Y, Wait)
	Dispatch({ type = Kind, x = X, y = Y, button = 1, finger = Id })
	Flush()
	if Wait ~= 0 then
		Frames(Wait or 2)
	end
end
"##;

/// Two fingers as a 0.747 touch client handles them (P6b, two captures that agree event for event): each touch has its
/// own InputObject and hover; the first finger on a button takes it (a second finger there gets MouseButton1Down and
/// Up only); GuiState goes Idle where any finger lifts or leaves and back to Press where a finger moves onto an object
/// a finger still down came down on; the legacy Mouse follows every finger; events in one frame keep their order.
#[test]
fn two_fingers_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{TWO_FINGER_SCENE}\n{}\n{}",
        r##"
local Client = {
	["B then F, F up first"] = {
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Down 450,150",
		"F.MouseEnter [450,150]",
		"F.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"Mouse.Button1Up 450,150",
		"F.MouseLeave [450,150]",
		"F.InputEnded t2[Touch End (450,150,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t2[Touch End (450,150,0) d=(0,0,0)] gp=false",
		"B.MouseButton1Up [150,150]",
		"B.Activated t1[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t1[Touch End (150,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
	},
	["B then F, B up first"] = {
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Down 450,150",
		"F.MouseEnter [450,150]",
		"F.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"B.MouseButton1Up [150,150]",
		"B.Activated t1[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t1[Touch End (150,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 450,150",
		"F.MouseLeave [450,150]",
		"F.InputEnded t2[Touch End (450,150,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t2[Touch End (450,150,0) d=(0,0,0)] gp=false",
	},
	["both on B, second up first"] = {
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Down [200,160]",
		"B.MouseEnter [200,160]",
		"B.InputBegan t2[Touch Begin (200,160,0) d=(0,0,0)]",
		"UIS.InputBegan t2[Touch Begin (200,160,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (200,160,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [200,160]",
		"B.MouseLeave [200,160]",
		"B.InputEnded t2[Touch End (200,160,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (200,160,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (200,160,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [150,150]",
		"B.Activated t1[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t1[Touch End (150,150,0) d=(0,0,0)]",
		"UIS.InputEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
	},
	["both on B, first up first"] = {
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Down [200,160]",
		"B.MouseEnter [200,160]",
		"B.InputBegan t2[Touch Begin (200,160,0) d=(0,0,0)]",
		"UIS.InputBegan t2[Touch Begin (200,160,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (200,160,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [150,150]",
		"B.Activated t1[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t1[Touch End (150,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t1[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [200,160]",
		"B.MouseLeave [200,160]",
		"B.InputEnded t2[Touch End (200,160,0) d=(0,0,0)]",
		"UIS.InputEnded t2[Touch End (200,160,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (200,160,0) d=(0,0,0)] gp=true",
	},
	["F held, tap B twice"] = {
		"Mouse.Button1Down 450,150",
		"F.MouseEnter [450,150]",
		"F.InputBegan t1[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t1[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t2[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [150,150]",
		"B.Activated t2[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t2[Touch End (150,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Down [160,150]",
		"B.MouseEnter [160,150]",
		"B.InputBegan t3[Touch Begin (160,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t3[Touch Begin (160,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t3[Touch Begin (160,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [160,150]",
		"B.Activated t3[Touch End (160,150,0) d=(0,0,0)] 1",
		"B.MouseButton1Click []",
		"B.MouseLeave [160,150]",
		"B.InputEnded t3[Touch End (160,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t3[Touch End (160,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t3[Touch End (160,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 450,150",
		"F.MouseLeave [450,150]",
		"F.InputEnded t1[Touch End (450,150,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t1[Touch End (450,150,0) d=(0,0,0)] gp=false",
	},
	["moves: B and F, then cross"] = {
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Down 450,150",
		"F.MouseEnter [450,150]",
		"F.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"B.MouseMoved [160,150]",
		"Mouse.Move 160,150",
		"B.InputChanged t1[Touch Change (160,150,0) d=(10,0,0)]",
		"UIS.InputChanged t1[Touch Change (160,150,0) d=(10,0,0)] gp=true",
		"UIS.TouchMoved t1[Touch Change (160,150,0) d=(10,0,0)] gp=true",
		"F.MouseMoved [460,150]",
		"Mouse.Move 460,150",
		"F.InputChanged t2[Touch Change (460,150,0) d=(10,0,0)]",
		"UIS.InputChanged t2[Touch Change (460,150,0) d=(10,0,0)] gp=false",
		"UIS.TouchMoved t2[Touch Change (460,150,0) d=(10,0,0)] gp=false",
		"Mouse.Move 350,150",
		"B.MouseLeave [350,150]",
		"B.InputEnded t1[Touch Change (350,150,0) d=(190,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputChanged t1[Touch Change (350,150,0) d=(190,0,0)] gp=false",
		"UIS.TouchMoved t1[Touch Change (350,150,0) d=(190,0,0)] gp=false",
		"B.MouseMoved [250,150]",
		"Mouse.Move 250,150",
		"F.MouseLeave [250,150]",
		"F.InputEnded t2[Touch Change (250,150,0) d=(-210,0,0)]",
		"F.GuiState=Idle",
		"B.MouseEnter [250,150]",
		"B.InputBegan t2[Touch Change (250,150,0) d=(-210,0,0)]",
		"B.GuiState=Press",
		"UIS.InputChanged t2[Touch Change (250,150,0) d=(-210,0,0)] gp=true",
		"UIS.TouchMoved t2[Touch Change (250,150,0) d=(-210,0,0)] gp=true",
		"F.MouseMoved [500,160]",
		"Mouse.Move 500,160",
		"F.MouseEnter [500,160]",
		"F.InputBegan t1[Touch Change (500,160,0) d=(150,10,0)]",
		"F.GuiState=Press",
		"UIS.InputChanged t1[Touch Change (500,160,0) d=(150,10,0)] gp=false",
		"UIS.TouchMoved t1[Touch Change (500,160,0) d=(150,10,0)] gp=false",
		"B.MouseButton1Up [250,150]",
		"B.MouseLeave [250,150]",
		"B.InputEnded t2[Touch End (250,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (250,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (250,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 500,160",
		"F.MouseLeave [500,160]",
		"F.InputEnded t1[Touch End (500,160,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (500,160,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t1[Touch End (500,160,0) d=(0,0,0)] gp=false",
	},
	["same frame downs and ups"] = {
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Down 450,150",
		"F.MouseEnter [450,150]",
		"F.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t2[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"B.MouseMoved [155,150]",
		"Mouse.Move 155,150",
		"B.InputChanged t1[Touch Change (155,150,0) d=(5,0,0)]",
		"UIS.InputChanged t1[Touch Change (155,150,0) d=(5,0,0)] gp=true",
		"UIS.TouchMoved t1[Touch Change (155,150,0) d=(5,0,0)] gp=true",
		"F.MouseMoved [455,150]",
		"Mouse.Move 455,150",
		"F.InputChanged t2[Touch Change (455,150,0) d=(5,0,0)]",
		"UIS.InputChanged t2[Touch Change (455,150,0) d=(5,0,0)] gp=false",
		"UIS.TouchMoved t2[Touch Change (455,150,0) d=(5,0,0)] gp=false",
		"Mouse.Button1Up 455,150",
		"F.MouseLeave [455,150]",
		"F.InputEnded t2[Touch End (455,150,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (455,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t2[Touch End (455,150,0) d=(0,0,0)] gp=false",
		"B.MouseButton1Up [155,150]",
		"B.Activated t1[Touch End (155,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [155,150]",
		"B.InputEnded t1[Touch End (155,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (155,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t1[Touch End (155,150,0) d=(0,0,0)] gp=true",
	},
	["same frame, reversed ids"] = {
		"Mouse.Button1Down 450,150",
		"F.MouseEnter [450,150]",
		"F.InputBegan t1[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t1[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t2[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [150,150]",
		"B.Activated t2[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t2[Touch End (150,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 450,150",
		"F.MouseLeave [450,150]",
		"F.InputEnded t1[Touch End (450,150,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t1[Touch End (450,150,0) d=(0,0,0)] gp=false",
	},
	["empty held, tap TB"] = {
		"Mouse.Button1Down 700,560",
		"UIS.InputBegan t1[Touch Begin (700,560,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t1[Touch Begin (700,560,0) d=(0,0,0)] gp=false",
		"Mouse.Button1Down 450,330",
		"TB.MouseEnter [450,330]",
		"TB.InputBegan t2[Touch Begin (450,330,0) d=(0,0,0)]",
		"TB.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (450,330,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (450,330,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 450,330",
		"TB.Focused",
		"TB.MouseLeave [450,330]",
		"TB.InputEnded t2[Touch End (450,330,0) d=(0,0,0)]",
		"TB.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (450,330,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (450,330,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 700,560",
		"UIS.InputEnded t1[Touch End (700,560,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t1[Touch End (700,560,0) d=(0,0,0)] gp=false",
	},
	["TB held, tap B, release TB"] = {
		"Mouse.Button1Down 450,330",
		"TB.MouseEnter [450,330]",
		"TB.InputBegan t1[Touch Begin (450,330,0) d=(0,0,0)]",
		"TB.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (450,330,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t1[Touch Begin (450,330,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Down [150,150]",
		"B.MouseEnter [150,150]",
		"B.InputBegan t2[Touch Begin (150,150,0) d=(0,0,0)]",
		"B.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (150,150,0) d=(0,0,0)] gp=true",
		"B.MouseButton1Up [150,150]",
		"B.Activated t2[Touch End (150,150,0) d=(0,0,0)] 0",
		"B.MouseButton1Click []",
		"B.MouseLeave [150,150]",
		"B.InputEnded t2[Touch End (150,150,0) d=(0,0,0)]",
		"B.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (150,150,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 450,330",
		"TB.Focused",
		"TB.MouseLeave [450,330]",
		"TB.InputEnded t1[Touch End (450,330,0) d=(0,0,0)]",
		"TB.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (450,330,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t1[Touch End (450,330,0) d=(0,0,0)] gp=true",
	},
	["TB focused, tap B2 with F held"] = {
		"Mouse.Button1Down 450,150",
		"TB.FocusLost false t1[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.MouseEnter [450,150]",
		"F.InputBegan t1[Touch Begin (450,150,0) d=(0,0,0)]",
		"F.GuiState=Press",
		"UIS.InputBegan t1[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchStarted t1[Touch Begin (450,150,0) d=(0,0,0)] gp=false",
		"B2.MouseButton1Down [450,470]",
		"B2.MouseEnter [450,470]",
		"B2.InputBegan t2[Touch Begin (450,470,0) d=(0,0,0)]",
		"B2.GuiState=Press",
		"UIS.InputBegan t2[Touch Begin (450,470,0) d=(0,0,0)] gp=true",
		"UIS.TouchStarted t2[Touch Begin (450,470,0) d=(0,0,0)] gp=true",
		"B2.MouseButton1Up [450,470]",
		"B2.Activated t2[Touch End (450,470,0) d=(0,0,0)] 0",
		"B2.MouseButton1Click []",
		"B2.MouseLeave [450,470]",
		"B2.InputEnded t2[Touch End (450,470,0) d=(0,0,0)]",
		"B2.GuiState=Idle",
		"UIS.InputEnded t2[Touch End (450,470,0) d=(0,0,0)] gp=true",
		"UIS.TouchEnded t2[Touch End (450,470,0) d=(0,0,0)] gp=true",
		"Mouse.Button1Up 450,150",
		"F.MouseLeave [450,150]",
		"F.InputEnded t1[Touch End (450,150,0) d=(0,0,0)]",
		"F.GuiState=Idle",
		"UIS.InputEnded t1[Touch End (450,150,0) d=(0,0,0)] gp=false",
		"UIS.TouchEnded t1[Touch End (450,150,0) d=(0,0,0)] gp=false",
	},
}
"##,
        r##"
local Got = {}
local function Scenario(Label, Fn)
	table.clear(Log)
	table.clear(Ids)
	NextId = 0
	Fn()
	Frames(3)
	Got[Label] = table.clone(Log)
end
Touch(1, BEGIN, 150, 150)
Touch(1, FINISH, 150, 150)
Frames(40)
Scenario("B then F, F up first", function()
	Touch(1, BEGIN, 150, 150)
	Touch(2, BEGIN, 450, 150)
	Touch(2, FINISH, 450, 150)
	Touch(1, FINISH, 150, 150)
end)
Frames(40)
Scenario("B then F, B up first", function()
	Touch(1, BEGIN, 150, 150)
	Touch(2, BEGIN, 450, 150)
	Touch(1, FINISH, 150, 150)
	Touch(2, FINISH, 450, 150)
end)
Frames(40)
Scenario("both on B, second up first", function()
	Touch(1, BEGIN, 150, 150)
	Touch(2, BEGIN, 200, 160)
	Touch(2, FINISH, 200, 160)
	Touch(1, FINISH, 150, 150)
end)
Frames(40)
Scenario("both on B, first up first", function()
	Touch(1, BEGIN, 150, 150)
	Touch(2, BEGIN, 200, 160)
	Touch(1, FINISH, 150, 150)
	Touch(2, FINISH, 200, 160)
end)
Frames(40)
Scenario("F held, tap B twice", function()
	Touch(1, BEGIN, 450, 150)
	Touch(2, BEGIN, 150, 150)
	Touch(2, FINISH, 150, 150)
	Touch(3, BEGIN, 160, 150)
	Touch(3, FINISH, 160, 150)
	Touch(1, FINISH, 450, 150)
end)
Frames(40)
Scenario("moves: B and F, then cross", function()
	Touch(1, BEGIN, 150, 150)
	Touch(2, BEGIN, 450, 150)
	Touch(1, CHANGE, 160, 150)
	Touch(2, CHANGE, 460, 150)
	Touch(1, CHANGE, 350, 150)
	Touch(2, CHANGE, 250, 150)
	Touch(1, CHANGE, 500, 160)
	Touch(2, FINISH, 250, 150)
	Touch(1, FINISH, 500, 160)
end)
Frames(40)
Scenario("same frame downs and ups", function()
	Touch(1, BEGIN, 150, 150, 0)
	Touch(2, BEGIN, 450, 150)
	Touch(1, CHANGE, 155, 150, 0)
	Touch(2, CHANGE, 455, 150)
	Touch(2, FINISH, 455, 150, 0)
	Touch(1, FINISH, 155, 150)
end)
Frames(40)
Scenario("same frame, reversed ids", function()
	Touch(2, BEGIN, 450, 150, 0)
	Touch(1, BEGIN, 150, 150)
	Touch(1, FINISH, 150, 150, 0)
	Touch(2, FINISH, 450, 150)
end)
Frames(40)
Scenario("empty held, tap TB", function()
	Touch(1, BEGIN, 700, 560)
	Touch(2, BEGIN, 450, 330)
	Touch(2, FINISH, 450, 330)
	Touch(1, FINISH, 700, 560)
end)
TB:ReleaseFocus()
Frames(45)
Scenario("TB held, tap B, release TB", function()
	Touch(1, BEGIN, 450, 330)
	Touch(2, BEGIN, 150, 150)
	Touch(2, FINISH, 150, 150)
	Touch(1, FINISH, 450, 330)
end)
Scenario("TB focused, tap B2 with F held", function()
	Touch(1, BEGIN, 450, 150)
	Touch(2, BEGIN, 450, 470)
	Touch(2, FINISH, 450, 470)
	Touch(1, FINISH, 450, 150)
end)
local Problems = {}
for Label, Expected in Client do
	local Lines = Got[Label] or {}
	local Same = #Lines == #Expected
	for I = 1, math.max(#Lines, #Expected) do
		if Lines[I] ~= Expected[I] then
			Same = false
			table.insert(Problems, Label .. " #" .. I .. "\n  r-interface:    " .. tostring(Lines[I]) .. "\n  client: " .. tostring(Expected[I]))
			break
		end
	end
end
assert(#Problems == 0, table.concat(Problems, "\n"))
"##
    );
    run(&lua, &engine, &source);
}

/// A fresh ScrollingFrame per case as in the P6b drag captures (200 x 300 at 100, 100, canvas 3000 tall, bar 8) and a
/// runner that reads CanvasPosition and GetScrollVelocity each frame before that frame's touch event, as the probe read
/// them at RenderStepped before sending.
const DRAG_SCENE: &str = r##"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
Root.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
Root.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
local S
local function Fresh(Start, Props)
	if S then
		S:Destroy()
	end
	S = Instance.new("ScrollingFrame")
	S.Name = "S"
	S.Position = UDim2.fromOffset(100, 100)
	S.Size = UDim2.fromOffset(200, 300)
	S.CanvasSize = UDim2.fromOffset(0, 3000)
	S.ScrollBarThickness = 8
	for K, V in Props or {} do
		S[K] = V
	end
	S.Parent = Root
	UpdateAll()
	if Start ~= 0 then
		S.CanvasPosition = Vector2.new(0, Start)
	end
	for _ = 1, 4 do
		StepDisplay(1 / 60)
	end
	Flush()
end
-- A plan: per frame false or { kind, y [, x, finger] } (or a list of them)
local function Plan(Moves, Y0)
	local Y = Y0 or 350
	local P = { { "down", Y } }
	for _, D in Moves do
		if D == 0 then
			table.insert(P, false)
		else
			Y += D
			table.insert(P, { "move", Y })
		end
	end
	table.insert(P, { "up", Y })
	return P
end
local function Rep(N, V)
	local T = {}
	for I = 1, N do
		T[I] = V
	end
	return T
end
local function Cat(...)
	local T = {}
	for _, List in { ... } do
		for _, V in List do
			table.insert(T, V)
		end
	end
	return T
end
local function Send(E)
	Dispatch({ type = E[1], x = E[3] or 200, y = E[2], button = 1, finger = E[4] or 0 })
end
local function Run(P, Rows)
	local Out = {}
	for K = 1, Rows do
		table.insert(Out, { y = S.CanvasPosition.Y, v = S:GetScrollVelocity().Y })
		local E = P[K]
		if E then
			if type(E[1]) == "table" then
				for _, One in E do
					Send(One)
				end
			else
				Send(E)
			end
		end
		Flush()
		StepDisplay(1 / 60)
	end
	Flush()
	return Out
end
"##;

/// Pulling a ScrollingFrame past its edges with a finger and letting go, as a 0.747 touch client draws it (P6b, fresh
/// frames driven one touch event per frame; the two captures agree to the 4th decimal): 1:1 inside the range, past an
/// edge min(previous + step, band(max(u, S))) with band(x) = (1 - 1 / (0.55 x / 300 + 1)) 300, then the 6 pi spring
/// back after the release.
#[test]
fn touch_pulls_past_the_edge_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{DRAG_SCENE}\n{}\n{}",
        r##"
local Client = {
	["edge pull step 2"] = { 0, 0, 0, 0, 0, 0, 0, 0, -2, -4, -6, -6.4579, -6.4579, -6.4579, -7.5073, -8.5492, -9.5837, -10.6109, -11.6309, -12.6437, -13.6494, -14.6481, -15.6398, -16.6247, -17.6028, -18.5741, -19.5388, -20.4969, -21.4485, -22.3936, -23.3323, -24.2647, -25.1908, -26.1108, -27.0246, -27.9323, -28.834, -29.7297, -30.6196, -31.5036, -32.3818, -33.2543, -34.1211, -34.9823, -35.838, -36.6881, -37.5328, -38.3721, -39.206, -40.0347, -40.8581, -41.6762, -41.6762, -40.0036, -36.2037, -31.5451, -26.767, -22.2724, -18.2558, -14.7861, -11.8604, -9.4375, -7.459, -5.8613, -4.583, -3.5679, -2.767, -2.1387, -1.648, -1.2664, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["edge pull step 4"] = { 0, 0, 0, 0, 0, -4, -6.4579, -6.4579, -8.5492, -10.6109, -12.6437, -14.6481, -16.6247, -18.5741, -20.4969, -22.3936, -24.2647, -26.1108, -27.9323, -29.7297, -31.5036, -33.2543, -34.9823, -36.6881, -38.3721, -40.0347, -41.6762, -41.6762, -40.0036, -36.2037, -31.5451, -26.767, -22.2724, -18.2558, -14.7861, -11.8604, -9.4375, -7.459, -5.8613, -4.583, -3.5679, -2.767, -2.1387, -1.648, -1.2664, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["edge pull step 5"] = { 0, 0, 0, 0, 0, -5, -8.0292, -8.0292, -10.6109, -13.1474, -15.6398, -18.0893, -20.4969, -22.8637, -25.1908, -27.4792, -29.7297, -31.9434, -34.1211, -36.2638, -38.3721, -40.447, -40.447, -38.8237, -35.1359, -30.6147, -25.9775, -21.6155, -17.7174, -14.35, -11.5106, -9.1592, -7.239, -5.6884, -4.4478, -3.4627, -2.6854, -2.0756, -1.5994, -1.2291, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["edge pull step 11"] = { 0, 0, 0, 0, -11, -11.6309, -17.1146, -22.3936, -27.4792, -32.3818, -37.1112, -41.6762, -41.6762, -40.0036, -36.2037, -31.5451, -26.767, -22.2724, -18.2558, -14.7861, -11.8604, -9.4375, -7.459, -5.8613, -4.583, -3.5679, -2.767, -2.1387, -1.648, -1.2664, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["edge pull step 12"] = { 0, 0, 0, -6.4579, -12.6437, -18.5741, -24.2647, -29.7297, -34.9823, -40.0347, -44.898, -44.898, -43.096, -39.0023, -33.9836, -28.8362, -23.9942, -19.6671, -15.9292, -12.7773, -10.1671, -8.0356, -6.3144, -4.9373, -3.8437, -2.9809, -2.304, -1.7754, -1.3643, -1.0459, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["inside 15 pull step 4"] = { 15, 15, 15, 15, 15, 11, 7, 3, -1, -5, -6.4579, -8.5492, -10.6109, -12.6437, -14.6481, -16.6247, -18.5741, -20.4969, -22.3936, -24.2647, -26.1108, -27.9323, -29.7297, -31.5036, -33.2543, -34.9823, -36.6881, -38.3721, -40.0347, -41.6762, -43.2972, -43.2972, -41.5595, -37.6118, -32.772, -27.8081, -23.1387, -18.9659, -15.3612, -12.3217, -9.8046, -7.7491, -6.0893, -4.7612, -3.7067, -2.8746, -2.2218, -1.7121, -1.3157, -1.0086, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["inside 5 pull step 10"] = { 5, 5, 5, 5, -5, -10.6109, -15.6398, -20.4969, -25.1908, -29.7297, -34.1211, -38.3721, -42.4893, -42.4893, -40.784, -36.9099, -32.1605, -27.2892, -22.7069, -18.612, -15.0746, -12.0918, -9.6216, -7.6045, -5.9757, -4.6724, -3.6375, -2.821, -2.1804, -1.6801, -1.2912, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["uneven pull 4/10"] = { 0, 0, 0, 0, -4, -7.5073, -9.5837, -14.6481, -16.6247, -21.4485, -23.3323, -27.9323, -29.7297, -34.1211, -34.1211, -32.7517, -29.6406, -25.8265, -21.9146, -18.2349, -14.9464, -12.1057, -9.7103, -7.7267, -6.1068, -4.7988, -3.7522, -2.9211, -2.2654, -1.751, -1.3492, -1.0369, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["fresh top pull 80 release"] = { 0, 0, 0, 0, -10, -10.6109, -15.6398, -20.4969, -25.1908, -29.7297, -34.1211, -38.3721, -38.3721, -36.8321, -33.3334, -29.0442, -24.6449, -20.5067, -16.8085, -13.6139, -10.9201, -8.6893, -6.8676, -5.3966, -4.2196, -3.285, -2.5477, -1.9691, -1.5173, -1.166, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["fresh top pull 80 hold10"] = { 0, 0, 0, 0, -10, -10.6109, -15.6398, -20.4969, -25.1908, -29.7297, -34.1211, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -38.3721, -36.8321, -33.3334, -29.0442, -24.6449, -20.5067, -16.8085, -13.6139, -10.9201, -8.6893, -6.8676, -5.3966, -4.2196, -3.285, -2.5477, -1.9691, -1.5173, -1.166, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["fresh top pull 160 release"] = { 0, 0, 0, 0, -10, -10.6109, -15.6398, -20.4969, -25.1908, -29.7297, -34.1211, -38.3721, -42.4893, -46.4789, -50.3467, -54.0984, -57.7389, -61.2732, -61.2732, -58.814, -53.2273, -46.3782, -39.3534, -32.7454, -26.8401, -21.7389, -17.4374, -13.8752, -10.9663, -8.6174, -6.738, -5.2456, -4.0681, -3.1443, -2.4229, -1.862, -1.4274, -1.0918, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
	["fresh bottom pull 80 release"] = { 2700, 2700, 2700, 2700, 2710, 2710.6108, 2715.6399, 2720.4968, 2725.1909, 2729.7297, 2734.1211, 2738.3721, 2738.3721, 2736.832, 2733.3335, 2729.0442, 2724.6448, 2720.5066, 2716.8086, 2713.6138, 2710.9202, 2708.6892, 2706.8677, 2705.3967, 2704.2197, 2703.2849, 2702.5476, 2701.969, 2701.5173, 2701.166, 2700, 2700, 2700, 2700, 2700, 2700, 2700, 2700, 2700 },
	["fresh drag from 30 past top, release"] = { 30, 30, 30, 30, 20, 10, 0, -10, -10.6109, -15.6398, -20.4969, -25.1908, -25.1908, -24.1798, -21.883, -19.0672, -16.1791, -13.4624, -11.0346, -8.9374, -7.1689, -5.7044, -4.5085, -3.5428, -2.7701, -2.1566, -1.6725, -1.2927, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
}
"##,
        r##"
local Uneven = {}
for I = 1, 6 do
	table.insert(Uneven, 4)
	table.insert(Uneven, 10)
end
local Cases = {
	["edge pull step 2"] = { Plan(Rep(50, 2), 120), 0 },
	["edge pull step 4"] = { Plan(Rep(25, 4), 120), 0 },
	["edge pull step 5"] = { Plan(Rep(20, 5), 120), 0 },
	["edge pull step 11"] = { Plan(Rep(10, 11), 120), 0 },
	["edge pull step 12"] = { Plan(Rep(9, 12), 120), 0 },
	["inside 15 pull step 4"] = { Plan(Rep(29, 4), 120), 15 },
	["inside 5 pull step 10"] = { Plan(Rep(11, 10), 120), 5 },
	["uneven pull 4/10"] = { Plan(Uneven, 120), 0 },
	["fresh top pull 80 release"] = { Plan(Rep(10, 10), 150), 0 },
	["fresh top pull 80 hold10"] = { Plan(Cat(Rep(10, 10), Rep(10, 0)), 150), 0 },
	["fresh top pull 160 release"] = { Plan(Rep(16, 10), 120), 0 },
	["fresh bottom pull 80 release"] = { Plan(Rep(10, -10)), 2700 },
	["fresh drag from 30 past top, release"] = { Plan(Rep(10, 10), 150), 30 },
}
local Problems = {}
for Label, Case in Cases do
	local Expected = Client[Label]
	assert(Expected, Label)
	Fresh(Case[2])
	local Got = Run(Case[1], #Expected)
	for K, Y in Expected do
		if math.abs(Got[K].y - Y) > 2e-3 then
			table.insert(Problems, string.format("%s row %d: r-interface %.4f, client %.4f", Label, K, Got[K].y, Y))
			break
		end
	end
end
assert(#Problems == 0, table.concat(Problems, "\n"))
"##
    );
    run(&lua, &engine, &source);
}

/// A touch drag's coasting as a 0.747 client runs it (P6b, clock-controlled captures; the gain from U14's frame-clock
/// captures): the release velocity is 1.3 x the mean of the finger's last 5 per-frame velocities (GetScrollVelocity
/// reports it, zero while dragging), each frame
/// the canvas moves v x 0.0165035 and v shrinks x 0.9612167, and it stops once |v| would fall under 17.477 px/s. The
/// drag starts past 10 px (that move scrolls nothing). A finger coming down on the frame stops it after that frame's
/// step; a touch elsewhere does not, nor does a script write of CanvasPosition.
#[test]
fn touch_drag_coasts_like_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{DRAG_SCENE}\n{}",
        r##"
local function Near(A, B, Tolerance, What)
	assert(math.abs(A - B) <= Tolerance, string.format("%s: %.6f vs %.6f", What, A, B))
end
-- 12 moves of 10 px up from 1000: the drag starts at the second move, then 1:1
Fresh(1000)
local Rows = Run(Plan(Rep(12, -10)), 140)
for K = 1, 4 do
	Near(Rows[K].y, 1000, 1e-4, "before the drag " .. K)
end
for K = 5, 14 do
	Near(Rows[K].y, 1000 + 10 * (K - 4), 1e-4, "dragging " .. K)
	Near(Rows[K].v, 0, 0, "no velocity while dragging " .. K)
end
-- The release (sent at row 14) shows at row 15 without a step
Near(Rows[15].y, 1100, 1e-4, "release frame")
Near(Rows[15].v, -1.3 * 600, 0.01, "release velocity")
local Last = 15
for K = 16, #Rows do
	local V0, V1 = Rows[K - 1].v, Rows[K].v
	Near(Rows[K].y - Rows[K - 1].y, -V0 * 0.0165035, 2e-3, "coast step " .. K)
	if V1 == 0 then
		Last = K
		break
	end
	Near(V1 / V0, 0.9612167, 1e-6, "coast decay " .. K)
end
assert(Last > 15, "the coast never stopped")
assert(math.abs(Rows[Last - 1].v) >= 17.477 and math.abs(Rows[Last - 1].v * 0.9612167) < 17.477, "stop threshold " .. Rows[Last - 1].v)
assert(Rows[Last + 1].y == Rows[Last].y, "still after the stop")

-- A drag of 8 moves from 1000, then: a second finger taps inside the frame 5 frames after the release (it stops the
-- coast after that frame's step), or taps outside it (the coast goes on)
local function Momentum(Tap)
	local P = Plan(Rep(8, -10))
	for I = #P + 1, 14 do
		P[I] = false
	end
	P[15] = { "down", Tap[2], Tap[1], 2 }
	P[16] = { "up", Tap[2], Tap[1], 2 }
	return P
end
Fresh(1000)
Rows = Run(Momentum({ 250, 300 }), 30)
Near(Rows[16].y - Rows[15].y, -Rows[15].v * 0.0165035, 2e-3, "the tap frame's step")
Near(Rows[16].v, 0, 0, "a tap inside stops the coast")
for K = 17, 30 do
	Near(Rows[K].y, Rows[16].y, 0, "stopped " .. K)
end
Fresh(1000)
Rows = Run(Momentum({ 450, 150 }), 30)
assert(Rows[30].v ~= 0 and Rows[30].y > Rows[20].y, "a tap outside the frame does not stop the coast")

-- A script write during the coast moves it, and the coast goes on from there
Fresh(1000)
local P = Plan(Rep(8, -10))
Rows = Run(P, 16)
S.CanvasPosition = Vector2.new(0, 500)
local V = S:GetScrollVelocity().Y
StepDisplay(1 / 60)
Near(S.CanvasPosition.Y, 500 - V * 0.0165035, 2e-3, "the coast after a script write")

-- ElasticBehavior Never: a pull past the top does not move the canvas; a fling stops at the edge
Fresh(0, { ElasticBehavior = Enum.ElasticBehavior.Never })
Rows = Run(Plan(Rep(10, 10), 150), 20)
for K = 1, 20 do
	Near(Rows[K].y, 0, 0, "never pull " .. K)
end
Fresh(300, { ElasticBehavior = Enum.ElasticBehavior.Never })
Rows = Run(Plan(Rep(6, 40), 150), 20)
Near(Rows[11].y, 0, 0, "never fling stops at the edge")
Near(Rows[12].v, 0, 0, "never fling velocity (it reads on for the frame it reaches the edge)")
Near(Rows[20].y, 0, 0, "never fling stays")
"##
    );
    run(&lua, &engine, &source);
}

/// A fling past an edge as a 0.747 client shows it (P6b): the coast carries on past the edge until a spring from rest
/// that began at the last frame inside (band(0.1714 |v| - 0.89 p) out) is nearer the edge, then the spring brings it
/// back. The client's two captures of each fling differ with their release velocities; r-interface's peak is within 10 % of
/// them and it settles within a frame of them.
#[test]
fn touch_flings_bounce_like_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{DRAG_SCENE}\n{}",
        r##"
local function Peak(Rows, Bottom)
	local Most, At = 0, 0
	for K, Row in Rows do
		local Over = Bottom and Row.y - 2700 or -Row.y
		if Over > Most then
			Most, At = Over, K
		end
	end
	return Most, At
end
local function Settle(Rows, Edge)
	for K = #Rows, 1, -1 do
		if Rows[K].y ~= Edge then
			return K + 1
		end
	end
	return 1
end
-- (client captures A and B: peak overscroll and the row it settles at)
local Cases = {
	{ "to top", Plan(Rep(6, 20), 150), 300, false, { 49.9967, 50.1326 }, { 38, 39 } },
	{ "hard to top", Plan(Rep(6, 40), 150), 300, false, { 92.7698, 94.0798 }, { 33, 33 } },
	{ "to bottom", Plan(Rep(6, -20)), 2400, true, { 48.2676, 43.5349 }, { 39, 39 } },
}
for _, Case in Cases do
	Fresh(Case[3])
	local Rows = Run(Case[2], 60)
	-- (r-interface's release velocity is the model's, the client's varies with its frame timing: 10 % on the peak; the bounce
	-- itself is checked against the captures from their own velocities in touch.rs)
	local Most = Peak(Rows, Case[4])
	local Lo, Hi = math.min(Case[5][1], Case[5][2]), math.max(Case[5][1], Case[5][2])
	assert(Most >= Lo * 0.9 and Most <= Hi * 1.1, string.format("%s: peak %.4f, client %.4f / %.4f", Case[1], Most, Case[5][1], Case[5][2]))
	local At = Settle(Rows, Case[4] and 2700 or 0)
	assert(At >= Case[6][1] - 1 and At <= Case[6][2] + 1, string.format("%s: settles at row %d, client %d / %d", Case[1], At, Case[6][1], Case[6][2]))
end
"##
    );
    run(&lua, &engine, &source);
}

/// A second finger and a dragged ScrollingFrame in a 0.747 client (P6b): a finger on the frame while another drags it
/// neither scrolls it nor counts as processed; when the dragging finger lifts the frame coasts until the other finger's
/// next move takes it over, and that finger scrolls past its own 10 px. A drag that starts on a button inside the frame
/// gives it MouseButton1Down and Up but no Click or Activated; a tap on the frame is not processed at the release, a
/// drag is, and its UIS InputEnded comes before the frame's MouseLeave; the frame gets no InputChanged from a drag that
/// starts on an Active button in it.
#[test]
fn touch_drag_with_two_fingers_matches_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{DRAG_SCENE}\n{}",
        r##"
local Log = {}
local function Watch()
	S.InputChanged:Connect(function(Input) table.insert(Log, "S.InputChanged " .. Input.Position.Y) end)
	S.MouseLeave:Connect(function() table.insert(Log, "S.MouseLeave") end)
end
local Conns = {}
for _, Name in { "TouchStarted", "InputEnded", "TouchEnded" } do
	table.insert(Conns, UIS[Name]:Connect(function(Input, Processed) table.insert(Log, "UIS." .. Name .. " " .. Input.Position.Y .. " " .. tostring(Processed)) end))
end
local function Add(P, K, E)
	if not P[K] then
		P[K] = {}
	elseif type(P[K][1]) ~= "table" then
		P[K] = { P[K] }
	end
	table.insert(P[K], E)
end
local function Pad(P, N)
	for I = 1, N do
		if P[I] == nil then
			P[I] = false
		end
	end
	return P
end
-- (d) finger 2 rests on the frame during finger 1's drag
Fresh(1000)
Watch()
table.clear(Log)
local P = Plan(Rep(10, -10))
Add(P, 6, { "down", 380, 260, 2 })
Add(P, 14, { "up", 380, 260, 2 })
local Rows = Run(Pad(P, 14), 20)
for K = 5, 12 do
	assert(Rows[K].y == 1000 + 10 * (K - 4), "finger 2 does not stop finger 1's drag, row " .. K)
end
local Joined = table.concat(Log, ", ")
assert(string.find(Joined, "UIS.TouchStarted 380 false", 1, true), Joined)
assert(string.find(Joined, "UIS.TouchEnded 380 false", 1, true), Joined)
-- (e) finger 1 drags 6 and holds, finger 2 moves on the frame, finger 1 lifts, finger 2 takes over
Fresh(1000)
P = {}
local function Drag(P, Finger, Start, X, Y0, N, D, Lift)
	Add(P, Start, { "down", Y0, X, Finger })
	local Y = Y0
	for I = 1, N do
		Y += D
		Add(P, Start + I, { "move", Y, X, Finger })
	end
	if Lift then
		Add(P, Start + N + 1, { "up", Y, X, Finger })
	end
	return Y
end
local Y1 = Drag(P, 1, 1, 160, 350, 6, -10, false)
Drag(P, 2, 9, 260, 380, 12, -10, true)
Add(P, 15, { "up", Y1, 160, 1 })
Rows = Run(Pad(P, 22), 24)
for K = 8, 16 do
	assert(Rows[K].y == 1040, "frozen while finger 1 holds and finger 2 moves, row " .. K)
end
assert(Rows[16].v ~= 0, "finger 1's release coasts")
local Coasted = Rows[17].y
assert(math.abs(Coasted - (1040 - Rows[16].v * 0.0165035)) < 2e-3, "one coast step before finger 2 takes over")
assert(Rows[17].v == 0 and Rows[18].y == Coasted and Rows[19].y == Coasted, "finger 2's first move stops the coast")
for K = 20, 22 do
	assert(math.abs(Rows[K].y - (Coasted + 10 * (K - 19))) < 1e-3, "finger 2 scrolls from its third move, row " .. K)
end
-- A drag from a button inside the frame, and a tap on the frame
Fresh(500)
local Inner = Instance.new("TextButton")
Inner.Position = UDim2.fromOffset(20, 600)
Inner.Size = UDim2.fromOffset(150, 60)
Inner.Parent = S
-- (a frame draws it: a touch in the frame it was made in would miss it, as in a client)
StepDisplay(1 / 60)
UpdateAll()
Watch()
for _, Name in { "MouseButton1Down", "MouseButton1Up", "MouseButton1Click", "Activated" } do
	Inner[Name]:Connect(function() table.insert(Log, "Inner." .. Name) end)
end
table.clear(Log)
Run(Pad(Plan(Rep(10, -3), 230), 12), 14)
Joined = table.concat(Log, ", ")
assert(string.find(Joined, "Inner.MouseButton1Down", 1, true) and string.find(Joined, "Inner.MouseButton1Up", 1, true), Joined)
assert(not string.find(Joined, "Inner.MouseButton1Click", 1, true) and not string.find(Joined, "Inner.Activated", 1, true), Joined)
assert(string.find(Joined, "UIS.InputEnded 200 true, S.MouseLeave", 1, true), Joined)
-- (the frame is only hovered below the button: no InputChanged, measured in two more clients, OT3)
assert(not string.find(Joined, "S.InputChanged", 1, true), Joined)
for _ = 1, 120 do
	StepDisplay(1 / 60)
end
Fresh(0)
Watch()
table.clear(Log)
Run(Pad(Plan({}, 300), 3), 6)
Joined = table.concat(Log, ", ")
assert(string.find(Joined, "UIS.TouchStarted 300 true", 1, true) and string.find(Joined, "S.MouseLeave, UIS.InputEnded 300 false", 1, true), Joined)
for _, C in Conns do
	C:Disconnect()
end
"##
    );
    run(&lua, &engine, &source);
}

/// --actions on a touch device with `finger` (input/actions.rs expands it into the click's and the drag's events): a
/// finger-0 drag scrolls a ScrollingFrame while finger 1 taps a button beside it, each touch with an InputObject of its
/// own, and the frame coasts on after the drag.
#[test]
fn touch_actions_name_their_fingers() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    run(
        &lua,
        &engine,
        r#"
local UIS = game:GetService("UserInputService")
local Root = Instance.new("ScreenGui")
Root.Name = "Fingers"
Root.IgnoreGuiInset = true
Root.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
local S = Instance.new("ScrollingFrame")
S.Name = "S"
S.Position = UDim2.fromOffset(100, 100)
S.Size = UDim2.fromOffset(200, 300)
S.CanvasSize = UDim2.fromOffset(0, 3000)
S.Parent = Root
local B = Instance.new("TextButton")
B.Name = "B"
B.Text = "0"
B.Position = UDim2.fromOffset(400, 100)
B.Size = UDim2.fromOffset(200, 100)
B.Parent = Root
B.Activated:Connect(function() B.Text = tostring(tonumber(B.Text) + 1) end)
local Seen = {}
UIS.TouchStarted:Connect(function(Input) table.insert(Seen, Input) end)
Root:SetAttribute("Seen", 0)
UIS.TouchEnded:Connect(function() Root:SetAttribute("Distinct", #Seen == 2 and Seen[1] ~= Seen[2]) end)
"#,
    );
    let actions = crate::engine::story::load_actions(
        &lua,
        r#"[
            {"t": 0.1, "type": "drag", "from": {"x": 200, "y": 350}, "to": {"x": 200, "y": 150}, "steps": 10, "duration": 0.1667},
            {"t": 0.15, "type": "click", "x": 450, "y": 150, "finger": 1}
        ]"#,
    )
    .unwrap();
    crate::engine::story::run_timeline(&lua, &engine, &actions, 0.5, 0.5, &mut crate::engine::story::input_dispatch).unwrap();
    run(
        &lua,
        &engine,
        r#"
local Root = game:GetService("Players").LocalPlayer.PlayerGui.Fingers
assert(Root.B.Text == "1", `finger 1's tap: {Root.B.Text}`)
assert(Root:GetAttribute("Distinct") == true, "two touches, two InputObjects")
local Y = Root.S.CanvasPosition.Y
assert(Y > 180, `finger 0's drag scrolled and coasted: {Y}`)
"#,
    );
}

const FAILURES_ASSERT: &str = "\nassert(#Failures == 0, table.concat(Failures, \"\\n\"))\n";

/// Steps for the undo tests: typed text, { key, shift?, ctrl? }, or a script action on `Target`
const UNDO_PRELUDE: &str = r##"
local Z = { "Z", ctrl = true }
local Y = { "Y", ctrl = true }
local SZ = { "Z", ctrl = true, shift = true }
local Target
local function Cur(N) return function() Target.CursorPosition = N end end
local function Sel(N) return function() Target.SelectionStart = N end end
local function SetText(S) return function() Target.Text = S end end
local function Release() Target:ReleaseFocus() end
local function Focus() Target:CaptureFocus() end
-- (the client waited 1 or 3 s here; r-interface's history has no clock)
local function Wait() end
local function Editable(On) return function() Target.TextEditable = On end end
local function Click(X, Yp)
	return function()
		Dispatch({ type = "move", x = X, y = Yp })
		Dispatch({ type = "down", x = X, y = Yp })
		Dispatch({ type = "up", x = X, y = Yp })
	end
end
local function Run(Label, Steps, Expected, Format)
	for Index, Step in Steps do
		if type(Step) == "string" then
			Dispatch({ type = "text", text = Step })
		elseif type(Step) == "function" then
			Step()
		else
			Press(Step[1], Step.shift, Step.ctrl)
		end
		UpdateAll()
		Flush()
		local Got = Format()
		if Got ~= Expected[Index] then
			table.insert(Failures, `{Label}, step {Index}: {Got}, the client {Expected[Index]}`)
			return
		end
	end
end
"##;

/// TextBox undo and redo, measured in a 0.747 client: every case in a fresh box (SourceSans 48 single-line, focused by
/// CaptureFocus), checked after each step against the client's Text, CursorPosition and SelectionStart (generated from
/// the capture). Runs without Studio's fonts (the one click lands before the first character in any font).
#[test]
fn textbox_undo_matches_a_client() {
    let (lua, engine) = start(900.0, 600.0);
    run(
        &lua,
        &engine,
        &format!(
            "{}{}{}{}{}",
            TEXTBOX_PRELUDE,
            UNDO_PRELUDE,
            r##"
local function U(Label, Text, Props, Steps, States)
	if Target then Target:Destroy() end
	Target = Instance.new("TextBox")
	Target.Position = UDim2.fromOffset(100, 100)
	Target.Size = UDim2.fromOffset(600, 80)
	Target.Font = Enum.Font.SourceSans
	Target.TextSize = 48
	Target.TextXAlignment = Enum.TextXAlignment.Left
	Target.ClearTextOnFocus = false
	Target.Text = Text
	for K, V in Props or {} do Target[K] = V end
	Target.Parent = Root
	UpdateAll()
	Target:CaptureFocus()
	UpdateAll()
	Flush()
	Run(Label, Steps, States, function()
		return string.format("%q %d/%d%s", Target.Text, Target.CursorPosition, Target.SelectionStart, if Target:IsFocused() then "" else " U")
	end)
end
"##,
            UNDO_CASES,
            FAILURES_ASSERT,
        ),
    );
}

const UNDO_CASES: &str = r######"
U("F1 type ab, Z Z Y Y", "", nil, { "a", "b", Z, Z, Y, Y }, { [==["a" 2/-1]==], [==["ab" 3/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["ab" 3/-1]==], [==["ab" 3/-1]==] })
U("F2 initial text, type, Z Z Y Y", "abc", nil, { "d", Z, Z, Y, Y }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abcd" 5/-1]==] })
U("F3 caret keys before the edit", "abcdef", nil, { { "Left" }, { "Left" }, { "Backspace" }, Z, Y }, { [==["abcdef" 6/-1]==], [==["abcdef" 5/-1]==], [==["abcef" 4/-1]==], [==["abcdef" 7/-1]==], [==["abcef" 4/-1]==] })
U("F4 click before the edit", "hello world", nil, { Click(112, 140), "x", Z, Y }, { [==["hello world" 1/-1]==], [==["xhello world" 2/-1]==], [==["hello world" 12/-1]==], [==["xhello world" 2/-1]==] })
U("F5 click between runs", "hello world", nil, { "x", Wait, Click(112, 140), "y", Z, Z, Y, Y }, { [==["hello worldx" 13/-1]==], [==["hello worldx" 13/-1]==], [==["hello worldx" 1/-1]==], [==["yhello worldx" 2/-1]==], [==["hello worldx" 1/-1]==], [==["hello world" 12/-1]==], [==["hello worldx" 1/-1]==], [==["yhello worldx" 2/-1]==] })
U("F6 script caret between runs", "", nil, { "ab", Cur(1), "x", Z, Z, Y, Y }, { [==["ab" 3/-1]==], [==["ab" 1/-1]==], [==["xab" 2/-1]==], [==["ab" 1/-1]==], [==["" 1/-1]==], [==["ab" 1/-1]==], [==["xab" 2/-1]==] })
U("F7 script caret, no open run", "abc", nil, { Cur(2), "x", Z, Y }, { [==["abc" 2/-1]==], [==["axbc" 3/-1]==], [==["abc" 4/-1]==], [==["axbc" 3/-1]==] })
U("F8 script caret after undo", "abc", nil, { "d", Z, Cur(2), "x", Z, Z, Y, Y }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 2/-1]==], [==["axbc" 3/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["axbc" 3/-1]==], [==["axbc" 3/-1]==] })
U("F9 script SelectionStart between runs", "abcd", nil, { "e", Sel(1), "x", Z, Z, Y, Y }, { [==["abcde" 6/-1]==], [==["abcde" 6/1]==], [==["x" 2/-1]==], [==["abcde" 6/1]==], [==["abcd" 5/-1]==], [==["abcde" 6/1]==], [==["x" 2/-1]==] })
U("F10 script Text between runs", "", nil, { "ab", SetText("zz"), "c", Z, Z, Z, Y, Y, Y }, { [==["ab" 3/-1]==], [==["zz" 3/-1]==], [==["zzc" 4/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["zzc" 4/-1]==], [==["zzc" 4/-1]==], [==["zzc" 4/-1]==] })
U("F11 two script Text writes", "s0", nil, { SetText("s1"), SetText("s2"), Z, Z, Y, Y }, { [==["s1" 3/-1]==], [==["s2" 3/-1]==], [==["s0" 3/-1]==], [==["s0" 3/-1]==], [==["s2" 3/-1]==], [==["s2" 3/-1]==] })
U("F12 script Text, caret, Text", "s0", nil, { SetText("s1"), Cur(1), SetText("s2"), Z, Z, Z, Y, Y, Y }, { [==["s1" 3/-1]==], [==["s1" 1/-1]==], [==["s2" 1/-1]==], [==["s0" 3/-1]==], [==["s0" 3/-1]==], [==["s0" 3/-1]==], [==["s2" 1/-1]==], [==["s2" 1/-1]==], [==["s2" 1/-1]==] })
U("F13 script Text then typing", "s0", nil, { SetText("s1"), "x", Z, Z, Y, Y }, { [==["s1" 3/-1]==], [==["s1x" 4/-1]==], [==["s0" 3/-1]==], [==["s0" 3/-1]==], [==["s1x" 4/-1]==], [==["s1x" 4/-1]==] })
U("F14 script Text of the same value mid run", "ab", nil, { "c", SetText("abc"), "d", Z, Z, Y }, { [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["ab" 3/-1]==], [==["ab" 3/-1]==], [==["abcd" 5/-1]==] })
U("F15 redo kept after new typing", "", nil, { "x", Z, "y", Y, Y, Z, Z, Z }, { [==["x" 2/-1]==], [==["" 1/-1]==], [==["y" 2/-1]==], [==["x" 2/-1]==], [==["x" 2/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
U("F16 undo, type, undo, redo", "", nil, { "a", Z, "b", Z, Y, Y, Y }, { [==["a" 2/-1]==], [==["" 1/-1]==], [==["b" 2/-1]==], [==["" 1/-1]==], [==["b" 2/-1]==], [==["b" 2/-1]==], [==["b" 2/-1]==] })
U("F17 Ctrl+Shift+Z redoes", "", nil, { "a", Z, SZ, SZ }, { [==["a" 2/-1]==], [==["" 1/-1]==], [==["a" 2/-1]==], [==["a" 2/-1]==] })
U("F19 caret moves only, Z", "abc", nil, { { "Left" }, { "Left" }, Z, Y }, { [==["abc" 3/-1]==], [==["abc" 2/-1]==], [==["abc" 2/-1]==], [==["abc" 2/-1]==] })
U("F20 Shift selection, Delete, Z", "hello world", nil, { { "Left", shift = true }, { "Left", shift = true }, { "Left", shift = true }, { "Delete" }, Z, Y }, { [==["hello world" 11/12]==], [==["hello world" 10/12]==], [==["hello world" 9/12]==], [==["hello wo" 9/-1]==], [==["hello world" 12/-1]==], [==["hello wo" 9/-1]==] })
U("F21 read-only box", "abc", { TextEditable = false }, { Z, Y, { "Left" }, Z }, { [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abc" 3/-1]==], [==["abc" 3/-1]==] })
U("F21b edit, then read-only, Z", "abc", nil, { "d", Editable(false), Z, Y, Editable(true), Z }, { [==["abcd" 5/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==] })
U("F22 release, unfocused write, focus, Z", "abc", nil, { "d", Release, SetText("xyz"), Focus, Z, Z, Z, Y, Y, Y }, { [==["abcd" 5/-1]==], [==["abcd" -1/-1 U]==], [==["xyz" -1/-1 U]==], [==["xyz" 4/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["xyz" 4/-1]==], [==["xyz" 4/-1]==], [==["xyz" 4/-1]==] })
U("F23 release, unfocused write, focus, type", "abc", nil, { "d", Release, SetText("xyz"), Focus, "e", Z, Z, Z, Y, Y, Y }, { [==["abcd" 5/-1]==], [==["abcd" -1/-1 U]==], [==["xyz" -1/-1 U]==], [==["xyz" 4/-1]==], [==["xyze" 5/-1]==], [==["xyz" 4/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["xyz" 4/-1]==], [==["xyze" 5/-1]==], [==["xyze" 5/-1]==] })
U("F24 release, focus, type", "abc", nil, { "d", Release, Focus, "e", Z, Z, Z, Y, Y }, { [==["abcd" 5/-1]==], [==["abcd" -1/-1 U]==], [==["abcd" 5/-1]==], [==["abcde" 6/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abcde" 6/-1]==] })
U("F25 Return submits, refocus, Z", "abc", nil, { "d", { "Return" }, Focus, Z, Y }, { [==["abcd" 5/-1]==], [==["abcd" -1/-1 U]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==] })
U("F26 ClearTextOnFocus", "abc", { ClearTextOnFocus = true }, { "x", Z, Z, Y, Y }, { [==["x" 2/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["x" 2/-1]==], [==["x" 2/-1]==] })
U("F27 undone, unfocused write, focus, Y", "abc", nil, { "d", Z, Release, SetText("q"), Focus, Y, Y, Z }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" -1/-1 U]==], [==["q" -1/-1 U]==], [==["q" 2/-1]==], [==["q" 2/-1]==], [==["q" 2/-1]==], [==["abc" 4/-1]==] })
U("F29 Ctrl+Backspace then typing", "one two", nil, { { "Backspace", ctrl = true }, "x", Z, Y }, { [==["one " 5/-1]==], [==["one x" 6/-1]==], [==["one two" 8/-1]==], [==["one x" 6/-1]==] })
U("F31 Escape releases, refocus, Z", "abc", nil, { "d", { "Escape" }, Focus, Z, Y }, { [==["abcd" 5/-1]==], [==["abcd" -1/-1 U]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==] })
U("F33 select after typing, Z", "abc", nil, { "d", { "Left", shift = true }, { "Left", shift = true }, Z, Y }, { [==["abcd" 5/-1]==], [==["abcd" 4/5]==], [==["abcd" 3/5]==], [==["abc" 4/-1]==], [==["abcd" 3/5]==] })
U("F34 Z, caret key, Y", "abc", nil, { "d", Z, { "Left" }, Y }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 3/-1]==], [==["abcd" 5/-1]==] })
U("F35 Z, script caret, Y", "abc", nil, { "d", Z, Cur(1), Y }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 1/-1]==], [==["abcd" 5/-1]==] })
U("F36 Z, type, Z Z, Y Y Y", "abc", nil, { "d", Z, "e", Z, Z, Y, Y, Y }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abce" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abce" 5/-1]==], [==["abce" 5/-1]==], [==["abce" 5/-1]==] })
U("F37 two runs, Z Z, type, Y Y Y, Z x4", "", nil, { "a", Cur(1), "b", Z, Z, "c", Y, Y, Y, Z, Z, Z, Z }, { [==["a" 2/-1]==], [==["a" 1/-1]==], [==["ba" 2/-1]==], [==["a" 1/-1]==], [==["" 1/-1]==], [==["c" 2/-1]==], [==["a" 1/-1]==], [==["ba" 2/-1]==], [==["ba" 2/-1]==], [==["a" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
U("F38 three runs, Z, type, Z Z Z", "", nil, { "a", Cur(1), "b", Cur(1), "c", Z, "x", Z, Z, Z, Y, Y, Y, Y }, { [==["a" 2/-1]==], [==["a" 1/-1]==], [==["ba" 2/-1]==], [==["ba" 1/-1]==], [==["cba" 2/-1]==], [==["ba" 1/-1]==], [==["xba" 2/-1]==], [==["ba" 1/-1]==], [==["a" 1/-1]==], [==["" 1/-1]==], [==["a" 1/-1]==], [==["ba" 1/-1]==], [==["xba" 2/-1]==], [==["xba" 2/-1]==] })
U("F39 Z Z, Y, type, Y, Z Z Z", "", nil, { "a", Cur(1), "b", Z, Z, Y, "c", Y, Z, Z, Z }, { [==["a" 2/-1]==], [==["a" 1/-1]==], [==["ba" 2/-1]==], [==["a" 1/-1]==], [==["" 1/-1]==], [==["a" 1/-1]==], [==["ca" 2/-1]==], [==["ba" 2/-1]==], [==["a" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
U("F40 script caret write ends run, same value", "ab", nil, { "c", Cur(4), "d", Z, Z }, { [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["ab" 3/-1]==] })
U("F41 script write equal text while undone", "abc", nil, { "d", Z, SetText("abc"), Y }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==] })
U("F42 Ctrl+Z with Shift released first", "", nil, { "a", Z, { "Y", ctrl = true, shift = true } }, { [==["a" 2/-1]==], [==["" 1/-1]==], [==["a" 2/-1]==] })
U("F43 Backspace no-op between", "", nil, { "a", { "Left" }, { "Backspace" }, "b", Z, Y }, { [==["a" 2/-1]==], [==["a" 1/-1]==], [==["a" 1/-1]==], [==["ba" 2/-1]==], [==["" 1/-1]==], [==["ba" 2/-1]==] })
U("F44 Ctrl+A then typing", "hello", nil, { { "A", ctrl = true }, "x", "y", Z, Y }, { [==["hello" 6/1]==], [==["x" 2/-1]==], [==["xy" 3/-1]==], [==["hello" 6/-1]==], [==["xy" 3/-1]==] })
U("G6 script caret then script Text, Z", "", nil, { "ab", Cur(1), SetText("zz"), Z, Y, Y }, { [==["ab" 3/-1]==], [==["ab" 1/-1]==], [==["zz" 1/-1]==], [==["" 1/-1]==], [==["zz" 1/-1]==], [==["zz" 1/-1]==] })
U("G7 script caret away and back, type", "", nil, { "ab", Cur(1), Cur(3), "x", Z, Z, Y, Y }, { [==["ab" 3/-1]==], [==["ab" 1/-1]==], [==["ab" 3/-1]==], [==["abx" 4/-1]==], [==["ab" 3/-1]==], [==["" 1/-1]==], [==["ab" 3/-1]==], [==["abx" 4/-1]==] })
U("G11 refocus with the same text, other caret", "ab", nil, { "c", Cur(1), "x", Z, Release, Focus, Y, Z, Z }, { [==["abc" 4/-1]==], [==["abc" 1/-1]==], [==["xabc" 2/-1]==], [==["abc" 1/-1]==], [==["abc" -1/-1 U]==], [==["abc" 4/-1]==], [==["xabc" 2/-1]==], [==["abc" 1/-1]==], [==["ab" 3/-1]==] })
U("G12 3 s pause", "", nil, { "a", Wait, "b", Z, Y }, { [==["a" 2/-1]==], [==["a" 2/-1]==], [==["ab" 3/-1]==], [==["" 1/-1]==], [==["ab" 3/-1]==] })
U("G13 Backspace back to the start text", "ab", nil, { { "Left" }, "x", { "Backspace" }, Z, Y, Y }, { [==["ab" 2/-1]==], [==["axb" 3/-1]==], [==["ab" 2/-1]==], [==["ab" 2/-1]==], [==["ab" 2/-1]==], [==["ab" 2/-1]==] })
U("G14 script caret write mid run, typing at the same place", "ab", nil, { "c", Cur(4), "d", Z, Z, Y, Y }, { [==["abc" 4/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["ab" 3/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==] })
U("G15 refocus not dirty, same text", "abc", nil, { "d", Z, Release, Focus, Y, Z }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" -1/-1 U]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==] })
U("G16 type, BS to start text, release, focus, type, Z Z Y Y", "", nil, { "a", { "Backspace" }, Release, Focus, "c", Z, Z, Y, Y }, { [==["a" 2/-1]==], [==["" 1/-1]==], [==["" -1/-1 U]==], [==["" 1/-1]==], [==["c" 2/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["c" 2/-1]==], [==["c" 2/-1]==] })
U("G17 script Text while undone", "abc", nil, { "d", Z, SetText("q"), Y, Z, Z }, { [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["q" 2/-1]==], [==["abcd" 5/-1]==], [==["abc" 4/-1]==], [==["abc" 4/-1]==] })
U("G18 script Text then caret then type", "s0", nil, { SetText("s1"), Cur(1), "x", Z, Z, Z, Y, Y, Y }, { [==["s1" 3/-1]==], [==["s1" 1/-1]==], [==["xs1" 2/-1]==], [==["s1" 1/-1]==], [==["s0" 3/-1]==], [==["s0" 3/-1]==], [==["s1" 1/-1]==], [==["xs1" 2/-1]==], [==["xs1" 2/-1]==] })
U("G19 click without an open run", "hello world", nil, { Click(112, 140), "x", Z, Z }, { [==["hello world" 1/-1]==], [==["xhello world" 2/-1]==], [==["hello world" 12/-1]==], [==["hello world" 12/-1]==] })
U("G20 Up/Down/Home/End keys mid run", "abc", nil, { "d", { "Home" }, "e", { "End" }, "f", Z, Y }, { [==["abcd" 5/-1]==], [==["abcd" 1/-1]==], [==["eabcd" 2/-1]==], [==["eabcd" 6/-1]==], [==["eabcdf" 7/-1]==], [==["abc" 4/-1]==], [==["eabcdf" 7/-1]==] })
U("G21 Ctrl+Z on Shift+Z (Shift first)", "", nil, { "a", { "Z", shift = true, ctrl = true }, Z }, { [==["a" 2/-1]==], [==["a" 2/-1]==], [==["" 1/-1]==] })
U("F45 typed run then Delete run after a caret write", "abcdef", nil, { "x", Cur(2), { "Delete" }, { "Delete" }, Z, Z, Y, Y }, { [==["abcdefx" 8/-1]==], [==["abcdefx" 2/-1]==], [==["acdefx" 2/-1]==], [==["adefx" 2/-1]==], [==["abcdefx" 2/-1]==], [==["abcdef" 7/-1]==], [==["abcdefx" 2/-1]==], [==["adefx" 2/-1]==] })
U("G22 type, Shift+Left, type over it, Z Z", "hello", nil, { "a", { "Left", shift = true }, "b", Z, Z, Y, Y }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["hellob" 7/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==], [==["helloa" 6/7]==], [==["hellob" 7/-1]==] })
U("G23 type, Shift+Left, Backspace, Z Z", "hello", nil, { "a", { "Left", shift = true }, { "Backspace" }, Z, Z, Y, Y }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==] })
U("G24 type, Ctrl+A, type, Z Z", "hello", nil, { "a", { "A", ctrl = true }, "b", Z, Z, Y }, { [==["helloa" 7/-1]==], [==["helloa" 7/1]==], [==["b" 2/-1]==], [==["helloa" 7/1]==], [==["hello" 6/-1]==], [==["helloa" 7/1]==] })
U("G25 type, Shift+Left, Ctrl+C, Right, type, Z Z", "hello", nil, { "a", { "Left", shift = true }, { "C", ctrl = true }, { "Right" }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["helloa" 6/7]==], [==["helloa" 7/-1]==], [==["helloab" 8/-1]==], [==["helloa" 7/-1]==], [==["hello" 6/-1]==] })
U("G26 type, Ctrl+X with nothing selected, type, Z Z", "hello", nil, { "a", { "X", ctrl = true }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 7/-1]==], [==["helloab" 8/-1]==], [==["hello" 6/-1]==], [==["hello" 6/-1]==] })
U("G27 type, Shift+Left, Ctrl+X, Z Z Y Y", "hello", nil, { "a", { "Left", shift = true }, { "X", ctrl = true }, Z, Z, Y, Y }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==] })
U("G28 Ctrl+X first, type, Z Z", "hello", nil, { { "Left", shift = true }, { "X", ctrl = true }, "b", Z, Z, Y, Y }, { [==["hello" 5/6]==], [==["hell" 5/-1]==], [==["hellb" 6/-1]==], [==["hello" 6/-1]==], [==["hello" 6/-1]==], [==["hellb" 6/-1]==], [==["hellb" 6/-1]==] })
U("G29 type, Shift+Left, Delete, type, Z Z", "hello", nil, { "a", { "Left", shift = true }, { "Delete" }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==], [==["hellob" 7/-1]==], [==["helloa" 6/7]==], [==["hello" 6/-1]==] })
U("G30 type, Ctrl+Backspace, type, Z Z", "hello world", nil, { "a", { "Backspace", ctrl = true }, "b", Z, Z }, { [==["hello worlda" 13/-1]==], [==["hello " 7/-1]==], [==["hello b" 8/-1]==], [==["hello world" 12/-1]==], [==["hello world" 12/-1]==] })
U("G31 two cuts, Z Z Z", "hello", nil, { { "Left", shift = true }, { "X", ctrl = true }, { "Left", shift = true }, { "X", ctrl = true }, Z, Z, Z }, { [==["hello" 5/6]==], [==["hell" 5/-1]==], [==["hell" 4/5]==], [==["hel" 4/-1]==], [==["hell" 4/5]==], [==["hello" 6/-1]==], [==["hello" 6/-1]==] })
U("G32 type, Shift+Left, Right, type, Z Z", "hello", nil, { "a", { "Left", shift = true }, { "Right" }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["helloa" 7/-1]==], [==["helloab" 8/-1]==], [==["helloa" 7/-1]==], [==["hello" 6/-1]==] })
U("G33 type, Ctrl+A, Right, type, Z Z", "hello", nil, { "a", { "A", ctrl = true }, { "Right" }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 7/1]==], [==["helloa" 7/-1]==], [==["helloab" 8/-1]==], [==["helloa" 7/-1]==], [==["hello" 6/-1]==] })
U("G35 type, Shift+Left, Shift+Right, type, Z Z", "hello", nil, { "a", { "Left", shift = true }, { "Right", shift = true }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["helloa" 7/-1]==], [==["helloab" 8/-1]==], [==["helloa" 7/-1]==], [==["hello" 6/-1]==] })
U("G36 type, Shift+Left, Left, type, Z Z", "hello", nil, { "a", { "Left", shift = true }, { "Left" }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 6/7]==], [==["helloa" 6/-1]==], [==["helloba" 7/-1]==], [==["helloa" 6/-1]==], [==["hello" 6/-1]==] })
U("G37 type, Shift+Home, Shift+End, type, Z Z", "hello", nil, { "a", { "Home", shift = true }, { "End", shift = true }, "b", Z, Z }, { [==["helloa" 7/-1]==], [==["helloa" 1/7]==], [==["helloa" 7/7]==], [==["helloab" 8/-1]==], [==["helloa" 7/7]==], [==["hello" 6/-1]==] })
U("G38 no edit before: Shift+Left, Right, type, Z", "hello", nil, { { "Left", shift = true }, { "Right" }, "b", Z, Z }, { [==["hello" 5/6]==], [==["hello" 6/-1]==], [==["hellob" 7/-1]==], [==["hello" 6/-1]==], [==["hello" 6/-1]==] })
"######;

/// P8's chained capture: one single-line and one MultiLine box across 17 cases, each case releasing the box, writing
/// its Text unfocused and focusing it again, so the history carries from case to case (redo kept after new typing,
/// the snapshot an unfocused write leaves at the next focus, focused script writes as one step).
#[test]
fn textbox_undo_history_carries_across_focus_like_a_client() {
    let (lua, engine) = start(900.0, 600.0);
    run(
        &lua,
        &engine,
        &format!(
            "{}{}{}{}{}",
            TEXTBOX_PRELUDE,
            UNDO_PRELUDE,
            r##"
local function C(Label, B, Text, Steps, Start, States)
	Target = B
	local function State() return string.format("%q %d/%d", B.Text, B.CursorPosition, B.SelectionStart) end
	B:ReleaseFocus()
	B.Text = Text
	B:CaptureFocus()
	UpdateAll()
	Flush()
	if State() ~= Start then
		table.insert(Failures, `{Label}, start: {State()}, the client {Start}`)
		return
	end
	Run(Label, Steps, States, State)
end
"##,
            CHAIN_CASES,
            FAILURES_ASSERT,
        ),
    );
}

const CHAIN_CASES: &str = r######"
C("chars then Z x4", T, "", { "a", "b", " ", "c", "d", Z, Z, Z, Z }, [==["" 1/-1]==], { [==["a" 2/-1]==], [==["ab" 3/-1]==], [==["ab " 4/-1]==], [==["ab c" 5/-1]==], [==["ab cd" 6/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("word space word", T, "", { "ab", " ", "cd", Z, Z, Z }, [==["" 1/-1]==], { [==["ab" 3/-1]==], [==["ab " 4/-1]==], [==["ab cd" 6/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("type, Left, type", T, "", { "ab", { "Left" }, "x", Z, Z, Z }, [==["" 1/-1]==], { [==["ab" 3/-1]==], [==["ab" 2/-1]==], [==["axb" 3/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("type, Backspace, type", T, "", { "abc", { "Backspace" }, "d", Z, Z, Z, Z }, [==["" 1/-1]==], { [==["abc" 4/-1]==], [==["ab" 3/-1]==], [==["abd" 4/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("Backspace x3 then Delete x2", T, "abcdefgh", { { "Left" }, { "Left" }, { "Left" }, { "Backspace" }, { "Backspace" }, { "Delete" }, { "Delete" }, Z, Z, Z }, [==["abcdefgh" 9/-1]==], { [==["abcdefgh" 8/-1]==], [==["abcdefgh" 7/-1]==], [==["abcdefgh" 6/-1]==], [==["abcdfgh" 5/-1]==], [==["abcfgh" 4/-1]==], [==["abcgh" 4/-1]==], [==["abch" 4/-1]==], [==["abcdefgh" 9/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("Backspace, Left, Backspace", T, "abcdefgh", { { "Backspace" }, { "Left" }, { "Backspace" }, Z, Z, Z }, [==["abcdefgh" 9/-1]==], { [==["abcdefg" 8/-1]==], [==["abcdefg" 7/-1]==], [==["abcdeg" 6/-1]==], [==["abcdefgh" 9/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("Ctrl+Backspace x2", T, "one two three", { { "Backspace", ctrl = true }, { "Backspace", ctrl = true }, Z, Z }, [==["one two three" 14/-1]==], { [==["one two " 9/-1]==], [==["one " 5/-1]==], [==["one two three" 14/-1]==], [==["" 1/-1]==] })
C("select-all replace", T, "hello", { { "A", ctrl = true }, "x", Z, Z }, [==["hello" 6/-1]==], { [==["hello" 6/1]==], [==["x" 2/-1]==], [==["hello" 6/-1]==], [==["" 1/-1]==] })
C("Z then Y x3", T, "", { "a", { "Left" }, "b", Z, Z, Y, Y, Y }, [==["" 1/-1]==], { [==["a" 2/-1]==], [==["a" 1/-1]==], [==["ba" 2/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["ba" 2/-1]==], [==["ba" 2/-1]==], [==["ba" 2/-1]==] })
C("Y with nothing undone", T, "abc", { "d", Y }, [==["abc" 4/-1]==], { [==["abcd" 5/-1]==], [==["abcd" 5/-1]==] })
C("undo past focus start", T, "start", { "x", Z, Z }, [==["start" 6/-1]==], { [==["startx" 7/-1]==], [==["start" 6/-1]==], [==["abc" 4/-1]==] })
C("release focus keeps history?", T, "start", { "x", Release, Focus, Z }, [==["start" 6/-1]==], { [==["startx" 7/-1]==], [==["startx" -1/-1]==], [==["startx" 7/-1]==], [==["start" 6/-1]==] })
C("script write while focused", T, "s0", { SetText("s1"), SetText("s2"), Z, Z, Z }, [==["s0" 3/-1]==], { [==["s1" 3/-1]==], [==["s2" 3/-1]==], [==["s0" 3/-1]==], [==["start" 6/-1]==], [==["abc" 4/-1]==] })
C("script cursor move between typing", T, "", { "ab", Cur(1), "x", Z, Z }, [==["" 1/-1]==], { [==["ab" 3/-1]==], [==["ab" 1/-1]==], [==["xab" 2/-1]==], [==["ab" 1/-1]==], [==["" 1/-1]==] })
C("ML Return groups", M, "", { "ab", { "Return" }, "cd", Z, Z, Z }, [==["" 1/-1]==], { [==["ab" 3/-1]==], [==["ab\
" 4/-1]==], [==["ab\
cd" 6/-1]==], [==["" 1/-1]==], [==["" 1/-1]==], [==["" 1/-1]==] })
C("long typing run", T, "", { "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", Z, Z }, [==["" 1/-1]==], { [==["a" 2/-1]==], [==["ab" 3/-1]==], [==["abc" 4/-1]==], [==["abcd" 5/-1]==], [==["abcde" 6/-1]==], [==["abcdef" 7/-1]==], [==["abcdefg" 8/-1]==], [==["abcdefgh" 9/-1]==], [==["abcdefghi" 10/-1]==], [==["abcdefghij" 11/-1]==], [==["abcdefghijk" 12/-1]==], [==["abcdefghijkl" 13/-1]==], [==["abcdefghijklm" 14/-1]==], [==["abcdefghijklmn" 15/-1]==], [==["abcdefghijklmno" 16/-1]==], [==["abcdefghijklmnop" 17/-1]==], [==["abcdefghijklmnopq" 18/-1]==], [==["abcdefghijklmnopqr" 19/-1]==], [==["abcdefghijklmnopqrs" 20/-1]==], [==["abcdefghijklmnopqrst" 21/-1]==], [==["abcdefghijklmnopqrstu" 22/-1]==], [==["abcdefghijklmnopqrstuv" 23/-1]==], [==["abcdefghijklmnopqrstuvw" 24/-1]==], [==["abcdefghijklmnopqrstuvwx" 25/-1]==], [==["abcdefghijklmnopqrstuvwxy" 26/-1]==], [==["abcdefghijklmnopqrstuvwxyz" 27/-1]==], [==["" 1/-1]==], [==["abc" 4/-1]==] })
C("slow typing (1 s pause)", T, "", { "a", Wait, "b", Z, Z }, [==["" 1/-1]==], { [==["a" 2/-1]==], [==["a" 2/-1]==], [==["ab" 3/-1]==], [==["" 1/-1]==], [==["abc" 4/-1]==] })
"######;

/// What Ctrl+C / Ctrl+X put on the clipboard, measured in a 0.747 client with a clipboard of the probe's own (copied
/// text read back after each case): the selection as it is, nothing without a selection, an empty text when
/// SelectionStart equals the caret; Shift+Delete deletes without copying and Ctrl+Insert does nothing.
#[test]
fn textbox_copy_and_cut_match_a_client() {
    let (lua, engine) = start(900.0, 600.0);
    run(
        &lua,
        &engine,
        &format!(
            "{}{}",
            TEXTBOX_PRELUDE,
            r##"
local function Copy(Label, B, Text, Cursor, Selection, Keys, WantClipboard, WantState, Props)
	B:ReleaseFocus()
	for K, V in Props or {} do B[K] = V end
	B:CaptureFocus()
	B.Text = Text
	B.CursorPosition = Cursor
	B.SelectionStart = Selection
	UpdateAll()
	TakeClipboard()
	for _, Key in Keys do Press(Key[1], Key.shift, Key.ctrl) end
	Flush()
	local Clipboard = TakeClipboard()
	local State = string.format("%q %d/%d", B.Text, B.CursorPosition, B.SelectionStart)
	if Clipboard ~= WantClipboard or State ~= WantState then
		table.insert(Failures, `{Label}: {Clipboard} {State}, the client {WantClipboard} {WantState}`)
	end
	for K in Props or {} do B[K] = not B[K] end
end
local C, X = { "C", ctrl = true }, { "X", ctrl = true }
Copy("copy LF", M, "a\nb", 4, 1, { C }, "a\nb", "\"a\\\nb\" 4/1")
Copy("copy CRLF", M, "a\r\nb", 5, 1, { C }, "a\r\nb", "\"a\\r\\\nb\" 5/1")
Copy("copy CR", M, "a\rb", 4, 1, { C }, "a\rb", "\"a\\rb\" 4/1")
Copy("copy, caret before the start", M, "hello world", 1, 6, { C }, "hello", "\"hello world\" 1/6")
Copy("copy without a selection", M, "hello", 3, -1, { C }, nil, "\"hello\" 3/-1")
Copy("cut without a selection", M, "hello", 3, -1, { X }, nil, "\"hello\" 3/-1")
Copy("cut in a read-only box", M, "hello world", 6, 1, { X }, "hello", "\"hello world\" 6/1", { TextEditable = false })
Copy("copy in a read-only box", M, "hello world", 6, 1, { C }, "hello", "\"hello world\" 6/1", { TextEditable = false })
Copy("Shift+Delete", M, "hello world", 6, 1, { { "Delete", shift = true } }, nil, "\" world\" 1/-1")
Copy("Ctrl+Insert", M, "hello world", 6, 1, { { "Insert", ctrl = true } }, nil, "\"hello world\" 6/1")
Copy("copy UTF-8", M, "\195\169\240\159\152\128z", 8, 1, { C }, "\195\169\240\159\152\128z", "\"\195\169\240\159\152\128z\" 8/1")
Copy("copy a tab and VT", M, "a\tb\11c", 6, 1, { C }, "a\tb\11c", "\"a\tb\11c\" 6/1")
Copy("cut", M, "hello world", 6, 1, { X }, "hello", "\" world\" 1/-1")
Copy("Ctrl+Shift+C", M, "hello world", 6, 1, { { "C", ctrl = true, shift = true } }, "hello", "\"hello world\" 6/1")
Copy("Ctrl+A, copy", T, "one two", 8, -1, { { "A", ctrl = true }, C }, "one two", "\"one two\" 8/1")
Copy("copy SelectionStart = caret", M, "hello", 3, 3, { C }, "", "\"hello\" 3/3")
assert(#Failures == 0, table.concat(Failures, "\n"))
"##
        ),
    );
}

/// The scene and plans of P6c's touch probes (a 0.747 touch client, parity backlog probe P6c-input): fresh 200 x
/// 300 ScrollingFrames at 100, 100 (canvas 3000, bar 8), touches one event per frame, rows read before each frame's
/// events. `Run` returns the frame's canvas, its GetScrollVelocity and an inner / overlapping frame's.
const P6C_SCENE: &str = r##"
local Players = game:GetService("Players")
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
Root.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
Root.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
local S
local Extra = {}
local function Steps(N)
	for _ = 1, N do
		StepDisplay(1 / 60)
	end
	Flush()
end
local function Make(Parent, Props)
	local F = Instance.new("ScrollingFrame")
	for K, V in Props do
		F[K] = V
	end
	F.Parent = Parent
	return F
end
-- Extras: { parent = "root" | nil (inside S), props = {...}, start = Vector2? }
local function Fresh(Props, Start, Extras)
	if S then
		S:Destroy()
	end
	for _, O in Extra do
		O:Destroy()
	end
	table.clear(Extra)
	local P = { Name = "S", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(200, 300), CanvasSize = UDim2.fromOffset(0, 3000), ScrollBarThickness = 8 }
	for K, V in Props or {} do
		P[K] = V
	end
	S = Make(Root, P)
	UpdateAll()
	if Start then
		S.CanvasPosition = Start
	end
	Steps(4)
	local Inner
	for _, E in Extras or {} do
		local F = Make(E.parent == "root" and Root or S, E.props)
		table.insert(Extra, F)
		UpdateAll()
		if E.start then
			Steps(2)
			F.CanvasPosition = E.start
		end
		Inner = F
	end
	if Extras then
		Steps(3)
	end
	return Inner
end
local KINDS = { [1] = "down", [2] = "move", [3] = "up" }
local BEGIN, CHANGE, FINISH = 1, 2, 3
local function Add(P, K, E)
	P[K] = P[K] or {}
	table.insert(P[K], E)
end
local function Drag(P, Finger, Start, X, Y, N, DX, DY, Lift)
	Add(P, Start, { Finger, BEGIN, X, Y })
	for I = 1, N do
		X += DX
		Y += DY
		Add(P, Start + I, { Finger, CHANGE, X, Y })
	end
	if Lift then
		Add(P, Start + N + 1, { Finger, FINISH, X, Y })
	end
end
local function Moves(P, X0, Y0, List)
	Add(P, 1, { 1, BEGIN, X0, Y0 })
	for I, M in List do
		Add(P, 1 + I, { 1, CHANGE, M[1], M[2] })
	end
	local Last = List[#List]
	Add(P, 2 + #List, { 1, FINISH, Last[1], Last[2] })
end
local function Ray(P, X0, Y0, A, N)
	local R = math.rad(A)
	local X, Y
	Add(P, 1, { 1, BEGIN, X0, Y0 })
	for I = 1, N do
		X = X0 + math.round(I * 4 * math.cos(R))
		Y = Y0 + math.round(I * 4 * math.sin(R))
		Add(P, 1 + I, { 1, CHANGE, X, Y })
	end
	Add(P, 2 + N, { 1, FINISH, X, Y })
end
local function Run(P, Rows, Hooks, Inner)
	local Out = {}
	for K = 1, Rows do
		local V = S:GetScrollVelocity()
		local Row = { y = S.CanvasPosition.Y, x = S.CanvasPosition.X, vy = V.Y, vx = V.X }
		if Inner then
			Row.iy = Inner.CanvasPosition.Y
			Row.ivy = Inner:GetScrollVelocity().Y
		end
		table.insert(Out, Row)
		for _, E in P[K] or {} do
			Dispatch({ type = KINDS[E[2]], x = E[3], y = E[4], button = 1, finger = E[1] })
		end
		if Hooks and Hooks[K] then
			Hooks[K]()
		end
		Flush()
		StepDisplay(1 / 60)
	end
	Flush()
	return Out
end
"##;

/// A finger and the ScrollingFrame it drags, in a 0.747 touch client (P6c, two sessions agreeing on every frame here;
/// data/studio/touch-drag-cases.luau), replayed frame by frame:
/// - the slop is more than 11.5 px from where the finger came down; past it the travel's longer axis must be one the
///   frame can scroll, else the touch never scrolls it (a drag that starts sideways on a vertical frame, or vertically
///   on a horizontal one); it decides at once when it is at least 1.7 times the shorter one or an exact diagonal, else
///   the drag starts at a move of more than 2 px along that axis that leaves it more than 20 px out (24 directions on
///   Y, X and XY frames; XY frames moved vertically are left out: the client never scrolls them, see the notes);
/// - the rubber band's length is the window along each axis (X frames 250 and 150 wide, Y frames 150 and 400 tall);
/// - the outermost frame that can scroll takes the finger: a frame inside another scrolls only when its ancestors
///   cannot; a disabled ancestor still takes it; a sibling drawn above takes it;
/// - ScrollingEnabled false: a disabled frame does not take a finger that comes down, holds a spring back, and stops
///   following a drag (a drag that had scrolled loses those moves and the first one after; one that had not catches up
///   the finger's travel; before the slop, the slop counts again from the first move after); the release coasts as
///   usual once it is enabled again.
#[test]
fn touch_drags_take_their_frame_and_axis_like_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{P6C_SCENE}\nlocal Client = (function()\n{}\nend)()\n{}",
        include_str!("../../../../data/studio/touch-drag-cases.luau"),
        r##"
local XY = Vector2.new
local Cases = {}
local function Case(Label, Props, Start, Build, Hooks, Extras)
	Cases[Label] = { Props, Start, Build, Hooks, Extras }
end
local Off = function(...)
	local T = {}
	local A = { ... }
	for I = 1, #A, 2 do
		local Value = A[I + 1]
		T[A[I]] = function() S.ScrollingEnabled = Value end
	end
	return T
end
-- the rubber band along X and for other window sizes
Case("A1 X 250x150 pull right", { Size = UDim2.fromOffset(250, 150), CanvasSize = UDim2.fromOffset(3000, 0) }, XY(0, 0), function(P) Drag(P, 1, 1, 150, 175, 10, 10, 0, true) end)
Case("A2 X 150x250 pull right", { Size = UDim2.fromOffset(150, 250), CanvasSize = UDim2.fromOffset(3000, 0) }, XY(0, 0), function(P) Drag(P, 1, 1, 120, 200, 10, 10, 0, true) end)
Case("A3 X 250x150 pull left at end", { Size = UDim2.fromOffset(250, 150), CanvasSize = UDim2.fromOffset(3000, 0) }, XY(2750, 0), function(P) Drag(P, 1, 1, 300, 175, 10, -10, 0, true) end)
Case("A4 Y 200x150 pull down", { Size = UDim2.fromOffset(200, 150) }, XY(0, 0), function(P) Drag(P, 1, 1, 200, 120, 10, 0, 10, true) end)
Case("A5 Y 200x400 pull down", { Size = UDim2.fromOffset(200, 400) }, XY(0, 0), function(P) Drag(P, 1, 1, 200, 120, 10, 0, 10, true) end)
-- frames inside frames, and a sibling over the frame
local function Inner(Props)
	local T = { Name = "I", Position = UDim2.fromOffset(20, 20), Size = UDim2.fromOffset(160, 120), ScrollBarThickness = 6 }
	for K, V in Props do
		T[K] = V
	end
	return T
end
local InnerY = { { props = Inner({ CanvasSize = UDim2.fromOffset(0, 1000) }) } }
local InnerX = { { props = Inner({ CanvasSize = UDim2.fromOffset(1000, 0) }) } }
local OuterX = { CanvasSize = UDim2.fromOffset(3000, 0) }
Case("C1 drag up on inner Y", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 220, 8, 0, -10, true) end, nil, InnerY)
Case("C3 drag up on inner X", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 220, 8, 0, -10, true) end, nil, InnerX)
Case("C4 drag left on inner X", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 250, 180, 8, -10, 0, true) end, nil, InnerX)
Case("C5 drag down on inner Y at its top", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 160, 8, 0, 10, true) end, nil, InnerY)
Case("N1 inner Y in outer X, drag up", OuterX, XY(1000, 0), function(P) Drag(P, 1, 1, 200, 220, 8, 0, -10, true) end, nil, InnerY)
Case("N2 inner Y in outer X, drag left", OuterX, XY(1000, 0), function(P) Drag(P, 1, 1, 250, 200, 8, -10, 0, true) end, nil, InnerY)
Case("N3 inner Y in a fixed outer, drag up", { CanvasSize = UDim2.fromOffset(0, 0) }, nil, function(P) Drag(P, 1, 1, 200, 220, 8, 0, -10, true) end, nil, InnerY)
Case("N4 inner Y at its end in outer Y, drag up", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 220, 8, 0, -10, true) end, nil, { { props = Inner({ CanvasSize = UDim2.fromOffset(0, 1000) }), start = XY(0, 880) } })
Case("N5 inner Y disabled outer Y, drag up", { ScrollingEnabled = false }, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 220, 8, 0, -10, true) end, nil, InnerY)
Case("N6 inner XY in outer Y, drag left", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 250, 200, 8, -10, 0, true) end, nil, { { props = Inner({ CanvasSize = UDim2.fromOffset(1000, 1000) }) } })
local Over = function(Canvas) return { parent = "root", props = { Name = "O", Position = UDim2.fromOffset(200, 150), Size = UDim2.fromOffset(200, 300), CanvasSize = Canvas, ZIndex = 2, ScrollBarThickness = 8 } } end
Case("O1 sibling above, drag up in overlap", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 250, 250, 8, 0, -10, true) end, nil, { Over(UDim2.fromOffset(0, 3000)) })
-- (the client's O2 ran with O1's frame still under it)
Case("O2 sibling above (X only), drag up in overlap", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 250, 250, 8, 0, -10, true) end, nil, { Over(UDim2.fromOffset(0, 3000)), Over(UDim2.fromOffset(3000, 0)) })
-- the slop and the axis: a first move, then 10 px steps up
local function MovesFrom(X0, Y0, List)
	return function(P) Moves(P, X0, Y0, List) end
end
Case("D1 8,8 then y", nil, XY(0, 1000), MovesFrom(200, 350, { { 208, 342 }, { 208, 332 }, { 208, 322 } }))
Case("D2 x20 then y", nil, XY(0, 1000), MovesFrom(200, 350, { { 220, 350 }, { 220, 340 }, { 220, 330 } }))
Case("D3 7,8 then y", nil, XY(0, 1000), MovesFrom(200, 350, { { 207, 342 }, { 207, 332 }, { 207, 322 } }))
Case("D4 6,6 12,12", nil, XY(0, 1000), MovesFrom(200, 350, { { 206, 344 }, { 212, 338 }, { 218, 332 }, { 224, 326 } }))
Case("D5 x12 only then y", nil, XY(0, 1000), MovesFrom(200, 350, { { 212, 350 }, { 212, 340 }, { 212, 330 } }))
Case("D6 x11 y1", nil, XY(0, 1000), MovesFrom(200, 350, { { 211, 349 }, { 211, 339 }, { 211, 329 } }))
for _, D in { { 0, -11 }, { 0, -12 }, { -3, -11 }, { -7, -9 }, { -6, -10 }, { -4, -11 }, { -8, -9 }, { -5, -11 }, { 3, -11 }, { 7, -9 }, { 6, -10 } } do
	Case(string.format("S %d,%d", D[1], D[2]), nil, XY(0, 1000), MovesFrom(200, 300, { { 200 + D[1], 300 + D[2] }, { 200 + D[1], 290 + D[2] }, { 200 + D[1], 280 + D[2] } }))
end
local function Up(X, Y, N)
	local T = { { 200 + X, 300 + Y } }
	for I = 1, N do
		table.insert(T, { 200 + X, 300 + Y - I * 10 })
	end
	return T
end
for _, D in { { 7, -12 }, { 6, -11 }, { 7, -13 }, { 6, -12 }, { 7, -14 }, { 5, -12 }, { -6, -11 }, { -6, -12 } } do
	Case(string.format("K %d,%d", D[1], D[2]), nil, XY(0, 1000), MovesFrom(200, 300, Up(D[1], D[2], 3)))
end
local function Rel(List)
	local T = {}
	for _, M in List do
		table.insert(T, { 200 + M[1], 300 + M[2] })
	end
	return T
end
Case("U1 7,-10 then 7,-15 7,-20 7,-25", nil, XY(0, 1000), MovesFrom(200, 300, Rel({ { 7, -10 }, { 7, -15 }, { 7, -20 }, { 7, -25 }, { 7, -35 }, { 7, -45 } })))
Case("U2 8,-9 then sideways", nil, XY(0, 1000), MovesFrom(200, 300, Rel({ { 8, -9 }, { 16, -10 }, { 24, -11 }, { 32, -12 }, { 32, -22 }, { 32, -32 } })))
Case("U3 8,-9 then 8,-19 8,-21 8,-31", nil, XY(0, 1000), MovesFrom(200, 300, Rel({ { 8, -9 }, { 8, -19 }, { 8, -21 }, { 8, -31 }, { 8, -41 } })))
Case("U4 7,-10 then 7,-18 7,-20 7,-22 7,-32", nil, XY(0, 1000), MovesFrom(200, 300, Rel({ { 7, -10 }, { 7, -18 }, { 7, -20 }, { 7, -22 }, { 7, -32 }, { 7, -42 } })))
local XYP = { CanvasSize = UDim2.fromOffset(3000, 3000) }
Case("V3 XY left 10", XYP, XY(1000, 1000), MovesFrom(200, 300, Rel({ { -10, 0 }, { -20, 0 }, { -30, 0 }, { -40, 0 }, { -50, 0 }, { -60, 0 }, { -70, 0 }, { -80, 0 } })))
Case("V8 Y reference up 10", nil, XY(0, 1000), MovesFrom(200, 300, Up(0, -10, 7)))
-- 24 directions on Y, X and XY frames: 4 px steps along the angle (screen degrees)
for _, F in { { "Y", nil, XY(0, 1000) }, { "X", { CanvasSize = UDim2.fromOffset(3000, 0) }, XY(1000, 0) }, { "XY", XYP, XY(1000, 1000) } } do
	for _, A in { 0, 20, 35, 40, 44, 45, 46, 50, 55, 70, 90, 110, 125, 134, 135, 136, 145, 160, 180, 225, 250, 270, 290, 315 } do
		Case(string.format("R %s %d", F[1], A), F[2], F[3], function(P) Ray(P, 200, 250, A, 8) end)
	end
end
-- ScrollingEnabled false: a spring, a frame disabled throughout, during a drag
Case("E3 spring, off at 14, on at 30", nil, XY(0, 0), function(P) Drag(P, 1, 1, 200, 150, 10, 0, 10, true) end, Off(14, false, 30, true))
Case("E4 finger on a disabled frame", { ScrollingEnabled = false }, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 8, 0, -10, true) end)
Case("E5 off during a drag", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 10, 0, -10, true) end, Off(6, false))
Case("E6 off during a drag, on before the lift", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 10, 0, -10, true) end, Off(5, false, 8, true))
Case("E6r off at 5, on at 8", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 10, 0, -10, true) end, Off(5, false, 8, true))
Case("E7 off at 4, on at 6", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 10, 0, -10, true) end, Off(4, false, 6, true))
Case("E8 off at 4, on at 9", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 12, 0, -10, true) end, Off(4, false, 9, true))
Case("E9 off before slop, on after", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 10, 0, -10, true) end, Off(1, false, 5, true))
Case("E11 off at 6, on at 7", nil, XY(0, 1000), function(P) Drag(P, 1, 1, 200, 350, 10, 0, -10, true) end, Off(6, false, 7, true))
local Problems = {}
local Checked = 0
local function Near(A, B)
	return math.abs(A - B) <= 2e-3
end
for Label, Expected in Client do
	local C = Cases[Label]
	if not C then
		table.insert(Problems, "no case " .. Label)
		continue
	end
	local Inner = Fresh(C[1], C[2], C[5])
	local P = {}
	C[3](P)
	local Rows = Run(P, #Expected.y, C[4], Inner)
	Checked += 1
	for K, Y in Expected.y do
		local X = Expected.x and Expected.x[K] or Expected.x0
		local Row = Rows[K]
		if not Near(Row.y, Y) or not Near(Row.x, X) or (Expected.inner and not Near(Row.iy, Expected.inner[K])) then
			table.insert(Problems, string.format("%s row %d: r-interface %.4f, %.4f (inner %s), client %.4f, %.4f (inner %s)", Label, K, Row.y, Row.x, tostring(Row.iy), Y, X, tostring(Expected.inner and Expected.inner[K])))
			break
		end
	end
	-- the release frame: whether the frame (or the inner one) coasts, and which way
	local V = Expected.v or { 0, 0, 0 }
	local Last = Rows[#Rows]
	local function Sign(N)
		return N > 0 and 1 or N < 0 and -1 or 0
	end
	if Sign(Last.vy) ~= Sign(V[1]) or Sign(Last.vx) ~= Sign(V[2]) or Sign(Last.ivy or 0) ~= Sign(V[3]) then
		table.insert(Problems, string.format("%s release: r-interface %.1f, %.1f, %.1f, client %s, %s, %s", Label, Last.vy, Last.vx, Last.ivy or 0, V[1], V[2], V[3]))
	end
end
assert(#Problems == 0, Checked .. " cases\n" .. table.concat(Problems, "\n"))
assert(Checked >= 120, "cases checked: " .. Checked)
"##
    );
    run(&lua, &engine, &source);
}

/// A finger that takes a dragged ScrollingFrame over, in a 0.747 touch client (P6c): it takes it at a move that
/// follows a move of its own in the frame before (one that rested since it came down takes it at its second move), and
/// its release velocity counts from where it was before that move (its first interval holds two moves): finger 1 drags
/// 6 moves of 10 px and holds, finger 2 moves on the frame, finger 1 lifts; finger 2's release reads 1.2 x a lone
/// drag's velocity after 6 moves, 1.33 x after 4, 1 x after 20 (client: 1.19 / 1.22, 1.37 / 1.33, 1.00 / 1.03 of its
/// own session's lone drag).
#[test]
fn touch_takeover_release_counts_from_the_move_before() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{P6C_SCENE}\n{}",
        r##"
local Lone = 1.3 * 600
local function Takeover(Label, Build, Rows)
	Fresh(nil, Vector2.new(0, 1000))
	local P = {}
	Build(P)
	local Out = Run(P, Rows)
	-- the coast of finger 1's release, the frame it stops (finger 2 took over) and finger 2's release velocity
	local Stopped, Release
	for K = 17, #Out do
		if not Stopped and Out[K].vy == 0 then
			Stopped = K
		elseif Stopped and not Release and Out[K].vy ~= 0 then
			Release = K
		end
	end
	assert(Stopped and Release, Label .. ": no takeover / release")
	return Stopped, -Out[Release].vy / Lone
end
local CHANGE, FINISH = 2, 3
-- moving all along (client T1: the coast stops at row 17, release 1.19 / 1.22 x)
local Stop, Ratio = Takeover("T1", function(P)
	Drag(P, 1, 1, 160, 350, 6, 0, -10, false)
	Drag(P, 2, 9, 260, 380, 12, 0, -10, true)
	Add(P, 15, { 1, FINISH, 160, 290 })
end, 40)
assert(Stop == 17 and math.abs(Ratio - 1.2) < 1e-3, string.format("T1: stopped at %d, ratio %.4f", Stop, Ratio))
-- 4 moves from the takeover (T7: 1.37 / 1.33)
Stop, Ratio = Takeover("T7", function(P)
	Drag(P, 1, 1, 160, 350, 6, 0, -10, false)
	Drag(P, 2, 9, 260, 380, 10, 0, -10, true)
	Add(P, 15, { 1, FINISH, 160, 290 })
end, 40)
assert(Stop == 17 and math.abs(Ratio - 4 / 3) < 1e-3, string.format("T7: stopped at %d, ratio %.4f", Stop, Ratio))
-- 20 moves from the takeover (T6: 1.00 / 1.03)
Stop, Ratio = Takeover("T6", function(P)
	Drag(P, 1, 1, 160, 350, 6, 0, -10, false)
	Drag(P, 2, 9, 260, 380, 26, 0, -10, true)
	Add(P, 15, { 1, FINISH, 160, 290 })
end, 50)
assert(Stop == 17 and math.abs(Ratio - 1) < 1e-3, string.format("T6: stopped at %d, ratio %.4f", Stop, Ratio))
-- a finger that rested since it came down takes the frame at its second move (T2: the coast steps once more, stops at
-- row 18; release 1.24 x, the model 1.25 x)
Stop, Ratio = Takeover("T2", function(P)
	Drag(P, 1, 1, 160, 350, 6, 0, -10, false)
	Add(P, 9, { 2, 1, 260, 380 })
	local Y = 380
	for K = 16, 21 do
		Y -= 10
		Add(P, K, { 2, CHANGE, 260, Y })
	end
	Add(P, 22, { 2, FINISH, 260, Y })
	Add(P, 15, { 1, FINISH, 160, 290 })
end, 40)
assert(Stop == 18 and math.abs(Ratio - 1.25) < 1e-3, string.format("T2: stopped at %d, ratio %.4f", Stop, Ratio))
"##
    );
    run(&lua, &engine, &source);
}

/// Touch releases as a 0.747 touch client gives them on the sim's frame clock (U14, IN12b: every frame exactly 1/60 s, two
/// sessions equal on every frame; data/studio/touch-release-cases.luau), replayed frame by frame (canvas Y and
/// GetScrollVelocity up to two frames after the last release):
/// - the release coasts at 1.3 x the mean of the velocities between the finger's last 6 samples: where it came down, then
///   its moves from the one that starts the drag (moves inside the slop are none, so a rest or a pause there stretches
///   the first interval); holding still before the lift changes nothing;
/// - a finger that takes the frame over starts its samples where it was before that move; its moves until its own drag
///   starts count where it came from; its release coasts even if that drag never started (a lone sample: no coast).
#[test]
fn touch_releases_count_like_a_frame_clocked_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{P6C_SCENE}\nlocal Client = (function()\n{}\nend)()\n{}",
        include_str!("../../../../data/studio/touch-release-cases.luau"),
        r##"
local Cases = {}
local function Rep(V, N)
	local T = {}
	for I = 1, N do
		T[I] = V
	end
	return T
end
local function Cat(...)
	local T = {}
	for _, L in { ... } do
		for _, V in L do
			table.insert(T, V)
		end
	end
	return T
end
-- one finger down at (200, 380), Rest frames still, one move a frame (dy; 0: none that frame), UpAfter frames still, up
local function Lone(Label, Moves, Rest, UpAfter)
	Cases[Label] = function(P)
		Rest = Rest or 0
		local X, Y = 200, 380
		Add(P, 1, { 1, BEGIN, X, Y })
		for I, D in Moves do
			if D ~= 0 then
				Y += D
				Add(P, 1 + Rest + I, { 1, CHANGE, X, Y })
			end
		end
		Add(P, 2 + Rest + #Moves + (UpAfter or 0), { 1, FINISH, X, Y })
	end
end
-- finger 1 drags 6 moves of 10 px from (160, 350) and lifts at frame 15; finger 2 comes down at frame 9 and moves on
-- (Moving: N moves of Step from frame 10) or rests until frame 16 (Still: N moves of Step from frame 16), then lifts
local function Moving(Label, N, Step)
	Cases[Label] = function(P)
		Drag(P, 1, 1, 160, 350, 6, 0, -10, false)
		Drag(P, 2, 9, 260, 380, N, 0, -(Step or 10), true)
		Add(P, 15, { 1, FINISH, 160, 290 })
	end
end
local function Still(Label, N, Step)
	Cases[Label] = function(P)
		Drag(P, 1, 1, 160, 350, 6, 0, -10, false)
		Add(P, 9, { 2, BEGIN, 260, 380 })
		local Y = 380
		for K = 16, 15 + N do
			Y -= Step or 10
			Add(P, K, { 2, CHANGE, 260, Y })
		end
		Add(P, 16 + N, { 2, FINISH, 260, Y })
		Add(P, 15, { 1, FINISH, 160, 290 })
	end
end
Lone("L10x8", Rep(-10, 8))
Lone("L10x8 again", Rep(-10, 8))
Lone("L10x20", Rep(-10, 20))
Lone("L5x20", Rep(-5, 20))
Lone("L20x10", Rep(-20, 10))
for K = 2, 8 do
	Lone("B30 then " .. K, Cat(Rep(-10, 4), { -30 }, Rep(-10, K)))
end
for K = 3, 7 do
	Lone("B50 then " .. K, Cat(Rep(-10, 4), { -50 }, Rep(-10, K)))
end
Lone("every other 20", { -10, -10, 0, -20, 0, -20, 0, -20, 0, -20, 0, -20, 0, -20 })
for _, Hold in { 1, 2, 4 } do
	Lone("L10x8 hold " .. Hold, Rep(-10, 8), 0, Hold)
end
for M = 1, 8 do
	Lone("N10 x" .. M, Rep(-10, M))
end
for M = 2, 10 do
	Lone("N5 x" .. M, Rep(-5, M))
end
for M = 1, 7 do
	Lone("N12 x" .. M, Rep(-12, M))
	Lone("N10 then 30 then 10 x" .. M, Cat({ -10, -30 }, Rep(-10, M)))
end
for _, Rest in { 1, 3 } do
	for M = 4, 7 do
		Lone(string.format("R%d N10 x%d", Rest, M), Rep(-10, M), Rest)
	end
end
for M = 2, 6 do
	Lone("10 pause3 then 10 x" .. M, Cat({ -10, 0, 0, 0 }, Rep(-10, M)))
end
for _, N in { 7, 8, 9, 10, 11, 12, 13, 14, 16, 26 } do
	Moving(string.format("M f2 moving, %d after", N - 6), N)
end
Moving("M f2 moving 12, 4 after", 10, 12)
Moving("M f2 moving 12, 6 after", 12, 12)
for N = 3, 12 do
	Still(string.format("S still, %d after", N), N)
end
Still("S still, 8 after, again", 8)
Still("S still, 8 after, 15 px", 8, 15)
Still("S still, 10 after, 15 px", 10, 15)
local Problems = {}
local Checked = 0
for Label, Expected in Client do
	local Build = Cases[Label]
	if not Build then
		table.insert(Problems, "no case " .. Label)
		continue
	end
	Fresh(nil, Vector2.new(0, 1000))
	local P = {}
	Build(P)
	local Rows = Run(P, #Expected.y)
	Checked += 1
	for K, Y in Expected.y do
		local Row = Rows[K]
		if math.abs(Row.y - Y) > 2e-3 or math.abs(Row.vy - Expected.v[K]) > 0.02 then
			table.insert(Problems, string.format("%s row %d: r-interface %.4f v %.4f, client %.4f v %.4f", Label, K, Row.y, Row.vy, Y, Expected.v[K]))
			break
		end
	end
end
assert(#Problems == 0, Checked .. " cases\n" .. table.concat(Problems, "\n"))
assert(Checked == 90, "cases checked: " .. Checked)
"##
    );
    run(&lua, &engine, &source);
}

#[test]
fn touch_tap_in_world_matches_studio_over_gui_and_across_the_top_bar() {
    let (lua, engine) = start_on("play", |device| {
        device.kind = Some(r_engine::client_profile::DeviceKind::Touch);
        device.viewport = Some((1920.0, 1080.0));
        device.topbar_inset = Some(58.0);
    });
    run(&lua, &engine, include_str!("../../../../data/studio/touch-tap-in-world.luau"));
}

#[test]
fn touch_tap_in_world_round_trips_both_axes_with_a_display_cutout() {
    let (lua, engine) = start_on("play", |device| {
        device.kind = Some(r_engine::client_profile::DeviceKind::Touch);
        device.safe_insets = Some([59.0, 0.0, 59.0, 21.0]);
        device.topbar_inset = Some(58.0);
    });
    run(&lua, &engine, r#"
local UIS = game:GetService("UserInputService")
local Tap, World
UIS.TouchTap:Connect(function(Positions) Tap = Positions[1] end)
UIS.TouchTapInWorld:Connect(function(Position) World = Position end)
Dispatch({ type = "down", x = 200, y = 150, finger = 1 })
StepDisplay(1 / 60)
Dispatch({ type = "up", x = 200, y = 150, finger = 1 })
StepDisplay(1 / 60)
Flush()
assert(Tap == Vector2.new(141, 92) and World == Vector2.new(200, 150))
"#);
}

// Touch gestures (gestures.rs) against a 0.747 client: data/studio/touch-gestures/ holds the cases (cases.luau, bounds.luau,
// same-frame.luau) and the lines a sim client on the frame clock logged for them with GESTURES on (client.json; two
// sessions equal on every line, U14B). The runner is the sim kit's: touches go out one plan step a frame, every
// UserInputService touch and gesture signal is logged with the step it fired in; 36 frames lie between two cases.

/// The sim kit's runner over the test hooks; `CASES` is replaced by a case list and `CLIENT` by the client's lines
const TOUCH_GESTURE_RUNNER: &str = r####"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local PlayerGui = Players.LocalPlayer:WaitForChild("PlayerGui")
local Cases = (function()
--@CASES@
end)()
local Client = [===[--@CLIENT@]===]
local Step = 0
local Lines = nil
local Out = {}
local function n(v)
	return string.format("%.9g", v)
end
local function v2(v)
	return "(" .. n(v.X) .. "," .. n(v.Y) .. ")"
end
local function list(t)
	local parts = {}
	for _, p in t do
		table.insert(parts, v2(p))
	end
	return "[" .. table.concat(parts, ";") .. "]"
end
local function L(...)
	if Lines then
		table.insert(Lines, Step .. " " .. table.concat({ ... }, " "))
	end
end
local function gp(b)
	return b and "gp" or "-"
end
UIS.TouchStarted:Connect(function(io, p) L("start", v2(io.Position), gp(p)) end)
UIS.TouchMoved:Connect(function(io, p) L("move", v2(io.Position), v2(io.Delta), gp(p)) end)
UIS.TouchEnded:Connect(function(io, p) L("end", v2(io.Position), gp(p)) end)
UIS.TouchTap:Connect(function(pos, p) L("Tap", list(pos), gp(p)) end)
-- TouchTapInWorld has its own Studio recording in data/studio/touch-tap-in-world.luau.
UIS.TouchLongPress:Connect(function(pos, state, p) L("LongPress", list(pos), state.Name, gp(p)) end)
UIS.TouchPan:Connect(function(pos, translation, velocity, state, p)
	L("Pan", list(pos), v2(translation), v2(velocity), state.Name, gp(p))
end)
UIS.TouchPinch:Connect(function(pos, scale, velocity, state, p)
	L("Pinch", list(pos), n(scale), n(velocity), state.Name, gp(p))
end)
UIS.TouchRotate:Connect(function(pos, rotation, velocity, state, p)
	-- (the recording has radians; Roblox's reference says degrees, which r-interface passes)
	L("Rotate", list(pos), n(math.rad(rotation)), n(math.rad(velocity)), state.Name, gp(p))
end)
UIS.TouchSwipe:Connect(function(direction, touches, p) L("Swipe", direction.Name, n(touches), gp(p)) end)
UIS.TouchDrag:Connect(function(direction, touches, p) L("Drag", direction.Name, n(touches), gp(p)) end)
local function Frames(N)
	for _ = 1, N do
		StepDisplay(1 / 60)
	end
	Flush()
end
local function Build(Scene)
	if not Scene then
		return nil
	end
	local G = Instance.new("ScreenGui")
	G.IgnoreGuiInset = true
	G.ScreenInsets = Enum.ScreenInsets.None
	G.ResetOnSpawn = false
	G.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
	G.Parent = PlayerGui
	local O = Instance.new(Scene.class)
	for K, V in Scene.props do
		if K == "Position" or K == "Size" or K == "CanvasSize" then
			O[K] = UDim2.fromOffset(V[1], V[2])
		elseif K == "ScrollingDirection" then
			O[K] = Enum.ScrollingDirection[V]
		else
			O[K] = V
		end
	end
	O.Parent = G
	if O:IsA("GuiButton") then
		for _, S in { "Activated", "MouseButton1Click", "InputBegan", "InputEnded" } do
			O[S]:Connect(function(io)
				L("gui." .. S, typeof(io) == "Instance" and io.UserInputState.Name or "")
			end)
		end
	end
	UpdateAll()
	return O
end
local KINDS = { [0] = "down", [1] = "move", [2] = "up" }
Frames(10)
for _, Case in Cases do
	local O = Build(Case.scene)
	Frames(4)
	Lines = { "### " .. Case.label }
	local Last = 0
	for K in Case.plan do
		Last = math.max(Last, K)
	end
	local Canvas = nil
	for K = 1, Last + Case.after do
		Step = K
		if O and O:IsA("ScrollingFrame") then
			local Text = v2(O.CanvasPosition)
			if Text ~= Canvas then
				L("canvas", Text)
				Canvas = Text
			end
		end
		for _, E in Case.plan[K] or {} do
			Dispatch({ type = KINDS[E[2]], x = E[3], y = E[4], button = 1, finger = E[1] })
		end
		Flush()
		StepDisplay(1 / 60)
	end
	Frames(1)
	for _, Line in Lines do
		table.insert(Out, Line)
	end
	Lines = nil
	if O then
		O.Parent:Destroy()
	end
	Frames(30)
end

"####;

/// The check the gesture runners end with: `Out` (r-interface's lines) against `Client` (the client's), line by line
const TOUCH_GESTURE_CHECK: &str = r####"
-- A line matches when its words match, numbers within 1e-4 of their size (the client's frame clock counts 100 ns ticks)
local function Numbers(Word)
	local Found = {}
	local Shape = string.gsub(Word, "%-?[%d%.]+e?%-?%d*", function(N)
		table.insert(Found, tonumber(N))
		return "#"
	end)
	return Shape, Found
end
local function Same(A, B)
	if A == B then
		return true
	end
	local WA, WB = string.split(A, " "), string.split(B, " ")
	if #WA ~= #WB then
		return false
	end
	for I = 1, #WA do
		if WA[I] ~= WB[I] then
			local SA, NA = Numbers(WA[I])
			local SB, NB = Numbers(WB[I])
			if SA ~= SB or #NA ~= #NB then
				return false
			end
			for J = 1, #NA do
				if not NA[J] or not NB[J] or math.abs(NA[J] - NB[J]) > 1e-4 * math.max(1, math.abs(NB[J])) then
					return false
				end
			end
		end
	end
	return true
end
-- IN12d (open): the client does not scroll an XY frame a finger drags vertically, and coasts it from the lift; r-interface
-- scrolls it as a Y frame (gui.luau's Z is one: its canvas is as wide as its window, which its bar narrows). Those cases' gestures are checked, their touch and CanvasPosition rows left out.
local UNSETTLED = { ["### in12d xy down"] = true, ["### in12d xy up"] = true, ["### swipe Z"] = true }
local function Settled(List)
	local Kept, Skip = {}, false
	for _, Line in List do
		if string.sub(Line, 1, 4) == "### " then
			Skip = UNSETTLED[Line] or false
		end
		if not (Skip and string.find(Line, "^%d+ %l")) then
			table.insert(Kept, Line)
		end
	end
	return Kept
end
Out = Settled(Out)
local Expected = Settled(string.split(Client, "\n"))
local Label = "?"
for I = 1, math.max(#Out, #Expected) do
	local A, B = Out[I], Expected[I]
	if B and string.sub(B, 1, 4) == "### " then
		Label = B
	end
	if not (A and B and Same(A, B)) then
		local Context = {}
		for J = math.max(1, I - 6), math.min(#Out, I + 6) do
			table.insert(Context, (J == I and "> " or "  ") .. Out[J])
		end
		error(string.format("line %d (%s) differs:\n r-interface:    %s\n client: %s\nr-interface around it:\n%s", I, Label, tostring(A), tostring(B), table.concat(Context, "\n")))
	end
end
"####;

/// The client's lines of `part` (data/studio/touch-gestures/client.json), one string
fn touch_gesture_client(part: &str) -> String {
    let client: Json = serde_json::from_str(include_str!("../../../../data/studio/touch-gestures/client.json")).expect("client.json");
    let lines: Vec<&str> = client[part].as_array().expect(part).iter().map(|line| line.as_str().unwrap()).collect();
    let lines = lines.join("\n");
    assert!(!lines.contains("]===]"));
    lines
}

/// Runs the cases of `cases` (a file of data/studio/touch-gestures/) and checks every line against the client's `part`
fn touch_gesture_part(cases: &str, part: &str) {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!("{TOUCH_GESTURE_RUNNER}\n{TOUCH_GESTURE_CHECK}")
        .replace("--@CASES@", cases)
        .replace("--@CLIENT@", &touch_gesture_client(part));
    run(&lua, &engine, &source);
}

/// 91 cases (taps held 1-14 frames and moved 3-20 px, two and three fingers, two taps in a row; long presses held 28-60
/// frames and moved before and after they begin, two fingers; pans at 0.5-30 px a frame on every axis, resting, held,
/// speeding up, every other frame, two fingers; pinches in and out at 2-10 px, one finger still; rotations each way, with
/// a pinch; a tap, press, pan and pinch on a TextButton, a Frame and a ScrollingFrame, pans into and out of a button,
/// IN12d's XY frame dragged on each axis), every line as the client's.
#[test]
fn touch_gestures_fire_like_a_frame_clocked_client() {
    touch_gesture_part(include_str!("../../../../data/studio/touch-gestures/cases.luau"), "cases");
}

/// Where gestures begin, as the client's: a pan past 120 px squared, TouchSwipe past 45000 px squared a second squared
/// (211.8 px/s no, 212.4 yes), a pinch 10 px of spread, a rotation 5 degrees; a pan's velocity over its last 9 samples.
#[test]
fn touch_gestures_begin_where_a_client_begins_them() {
    touch_gesture_part(include_str!("../../../../data/studio/touch-gestures/bounds.luau"), "bounds");
}

/// Two fingers in one frame, as the client's: the two-finger recognizers run at the frame's last move only, whatever order
/// the moves came in; the pan's sample is that last move's centroid step.
#[test]
fn touch_gestures_take_a_frames_fingers_together_like_a_client() {
    touch_gesture_part(include_str!("../../../../data/studio/touch-gestures/same-frame.luau"), "same-frame");
}

/// The GuiObject cases' helpers (the sim kit's prelude, over the test hooks): logging, a ScreenGui, touches one plan step a
/// frame (`Steps`), and a GuiObject's gesture signals logged (`Watch`)
const TOUCH_GESTURE_GUI_PRELUDE: &str = r####"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local PlayerGui = Players.LocalPlayer:WaitForChild("PlayerGui")
local Client = [===[--@CLIENT@]===]
local Step = 0
local Out = {}
local Lines = nil
local function n(v)
	return string.format("%.9g", v)
end
local function v2(v)
	return "(" .. n(v.X) .. "," .. n(v.Y) .. ")"
end
local function list(t)
	local parts = {}
	for _, p in t do
		table.insert(parts, v2(p))
	end
	return "[" .. table.concat(parts, ";") .. "]"
end
local function L(...)
	if Lines then
		table.insert(Lines, Step .. " " .. table.concat({ ... }, " "))
	end
end
local function gp(b)
	return b and "gp" or "-"
end
local function Frames(N)
	for _ = 1, N do
		StepDisplay(1 / 60)
	end
	Flush()
end
local function Screen(Name)
	local G = Instance.new("ScreenGui")
	G.Name = Name
	G.IgnoreGuiInset = true
	G.ScreenInsets = Enum.ScreenInsets.None
	G.ResetOnSpawn = false
	G.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
	G.Parent = PlayerGui
	return G
end
local function Make(Class, Parent, X, Y, W, H, Props)
	local O = Instance.new(Class)
	O.Position = UDim2.fromOffset(X, Y)
	O.Size = UDim2.fromOffset(W, H)
	for K, V in Props or {} do
		O[K] = V
	end
	O.Parent = Parent
	return O
end
local KINDS = { [0] = "down", [1] = "move", [2] = "up" }
-- plan[k]: touches sent at step k; then Gap frames to the next one's first step
local function Steps(Plan, Count, Gap)
	for K = 1, Count do
		Step = K
		for _, E in Plan[K] or {} do
			Dispatch({ type = KINDS[E[2]], x = E[3], y = E[4], button = 1, finger = E[1] })
		end
		Flush()
		StepDisplay(1 / 60)
	end
	Frames(Gap - 1)
end
local function Watch(O, Label)
	O.TouchTap:Connect(function(Pos) L(Label .. ".Tap", list(Pos)) end)
	O.TouchLongPress:Connect(function(Pos, State) L(Label .. ".LongPress", list(Pos), State.Name) end)
	O.TouchPan:Connect(function(Pos, Translation, Velocity, State)
		L(Label .. ".Pan", list(Pos), v2(Translation), v2(Velocity), State.Name)
	end)
	O.TouchPinch:Connect(function(Pos, Scale, Velocity, State) L(Label .. ".Pinch", list(Pos), n(Scale), n(Velocity), State.Name) end)
	O.TouchRotate:Connect(function(Pos, Rotation, Velocity, State)
		L(Label .. ".Rotate", list(Pos), n(math.rad(Rotation)), n(math.rad(Velocity)), State.Name)
	end)
	O.TouchSwipe:Connect(function(Direction, Touches) L(Label .. ".Swipe", Direction.Name, n(Touches)) end)
end
Frames(10)
"####;

/// The GuiObject cases (data/studio/touch-gestures/gui.luau) on their scene, as the sim kit ran them
const TOUCH_GESTURE_GUI_CASES: &str = r####"
local Cases = (function()
--@CASES@
end)()
UIS.TouchTap:Connect(function(Pos, P) L("UIS.Tap", list(Pos), gp(P)) end)
UIS.TouchLongPress:Connect(function(Pos, State, P) L("UIS.LongPress", list(Pos), State.Name, gp(P)) end)
UIS.TouchPan:Connect(function(Pos, Translation, Velocity, State, P)
	L("UIS.Pan", list(Pos), v2(Translation), v2(Velocity), State.Name, gp(P))
end)
UIS.TouchPinch:Connect(function(Pos, Scale, Velocity, State, P) L("UIS.Pinch", list(Pos), n(Scale), n(Velocity), State.Name, gp(P)) end)
UIS.TouchRotate:Connect(function(Pos, Rotation, Velocity, State, P)
	L("UIS.Rotate", list(Pos), n(math.rad(Rotation)), n(math.rad(Velocity)), State.Name, gp(P))
end)
UIS.TouchSwipe:Connect(function(Direction, Touches, P) L("UIS.Swipe", Direction.Name, n(Touches), gp(P)) end)
local G = Screen("Gesture")
local P = Make("Frame", G, 50, 50, 150, 150, { Name = "P", Active = false })
local Q = Make("Frame", G, 250, 50, 150, 150, { Name = "Q", Active = true })
local R = Make("Frame", G, 450, 50, 150, 150, { Name = "R", Active = true })
local T = Make("TextButton", G, 650, 50, 120, 150, { Name = "T" })
local U = Make("TextButton", G, 50, 250, 150, 150, { Name = "U" })
local V = Make("Frame", G, 250, 250, 200, 200, { Name = "V", Active = true })
local W = Make("Frame", V, 50, 50, 100, 100, { Name = "W", Active = true })
local X = Make("Frame", G, 500, 250, 250, 200, { Name = "X", Active = false })
local Y = Make("TextButton", X, 25, 25, 100, 100, { Name = "Y" })
local Z = Make("ScrollingFrame", G, 50, 470, 200, 120, { Name = "Z", CanvasSize = UDim2.fromOffset(200, 400) })
for _, O in { P, R, V, X, Y, Z } do
	Watch(O, O.Name)
end
U.TouchTap:Connect(function(Pos) L("U.Tap", list(Pos)) end)
UIS.TouchEnded:Connect(function(IO, Pr) L("end", v2(IO.Position), gp(Pr)) end)
UpdateAll()
for _, Case in Cases do
	Lines = { "### " .. Case.label }
	local Last = 0
	for K in Case.plan do
		Last = math.max(Last, K)
	end
	Steps(Case.plan, Last + Case.after, 2)
	Z.CanvasPosition = Vector2.zero
	Frames(30)
	for _, Line in Lines do
		table.insert(Out, Line)
	end
	Lines = nil
end
"####;

/// The client's stages for a GuiObject's handler (the sim kit's gui4 and gui6): with none anywhere only a tap reads
/// processed over an Active object; once a script connects a gesture signal of a GuiObject in the ScreenGui every
/// gesture does, and goes on after the disconnect; indexing the signal changes nothing
const TOUCH_GESTURE_GUI_STAGES: &str = r####"
Lines = {}
UIS.TouchTap:Connect(function(_, P) L("UIS.Tap", gp(P)) end)
UIS.TouchLongPress:Connect(function(_, S, P) L("UIS.LongPress", S.Name, gp(P)) end)
UIS.TouchPinch:Connect(function(_, _, _, S, P) L("UIS.Pinch", S.Name, gp(P)) end)
UIS.TouchSwipe:Connect(function(D, _, P) L("UIS.Swipe", D.Name, gp(P)) end)
local G = Screen("One")
local G2 = Screen("Two")
local B0 = Make("TextButton", G, 50, 50, 150, 150, { Name = "B0" })
local F1 = Make("Frame", G, 250, 50, 150, 150, { Name = "F1", Active = true })
local Far = Make("Frame", G, 600, 400, 50, 50, { Name = "Far" })
local Far2 = Make("Frame", G2, 700, 500, 50, 50, { Name = "Far2" })
UpdateAll()
local function Stage(Label)
	table.insert(Lines, "### " .. Label)
	for _, Spot in { { "B0", 125, 125 }, { "F1", 325, 125 } } do
		local X, Y = Spot[2], Spot[3]
		table.insert(Lines, "## tap " .. Spot[1])
		Steps({ [1] = { { 1, 0, X, Y } }, [3] = { { 1, 2, X, Y } } }, 10, 30)
		table.insert(Lines, "## press " .. Spot[1])
		Steps({ [1] = { { 1, 0, X, Y } }, [36] = { { 1, 2, X, Y } } }, 40, 30)
		table.insert(Lines, "## pinch " .. Spot[1])
		local Plan = { [1] = { { 1, 0, X - 20, Y }, { 2, 0, X + 20, Y } } }
		for I = 1, 4 do
			Plan[1 + I] = { { 1, 1, X - 20 - 4 * I, Y }, { 2, 1, X + 20 + 4 * I, Y } }
		end
		Plan[7] = { { 1, 2, X - 36, Y }, { 2, 2, X + 36, Y } }
		Steps(Plan, 10, 30)
		table.insert(Lines, "## swipe " .. Spot[1])
		Steps({ [1] = { { 1, 0, X, Y } }, [2] = { { 1, 1, X, Y - 12 } }, [3] = { { 1, 1, X, Y - 24 } }, [4] = { { 1, 1, X, Y - 36 } }, [5] = { { 1, 2, X, Y - 36 } } }, 10, 30)
	end
end
--@STAGES@
Out = Lines
"####;

/// A tap, a press, a pinch and a swipe on a TextButton and an Active Frame in each stage `stages` runs
fn touch_gesture_gui_stages(part: &str, stages: &str) {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!("{TOUCH_GESTURE_GUI_PRELUDE}\n{TOUCH_GESTURE_GUI_STAGES}\n{TOUCH_GESTURE_CHECK}")
        .replace("--@CLIENT@", &touch_gesture_client(part))
        .replace("--@STAGES@", stages);
    run(&lua, &engine, &source);
}

/// GuiObject gestures, as the client's (39 cases on one scene, two sessions equal): the topmost Active GuiObject at a
/// gesture's point gets its signal before UserInputService, which reads processed; one that is not Active gets none, an
/// Active one without handlers keeps it from the objects below; a pan's point is its centroid at each event (it changes
/// objects as it moves), a swipe's where the pan began, a pinch's and a rotation's the fingers' middle.
#[test]
fn touch_gestures_reach_guiobjects_like_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!("{TOUCH_GESTURE_GUI_PRELUDE}\n{TOUCH_GESTURE_GUI_CASES}\n{TOUCH_GESTURE_CHECK}")
        .replace("--@CASES@", include_str!("../../../../data/studio/touch-gestures/gui.luau"))
        .replace("--@CLIENT@", &touch_gesture_client("gui"));
    run(&lua, &engine, &source);
}

/// Only a tap reads processed over an Active object until a script connects a GuiObject's gesture signal in its
/// ScreenGui; then every gesture does, also after the disconnect (and a handler in another ScreenGui changes nothing).
#[test]
fn touch_gestures_land_on_guiobjects_once_a_screengui_listens() {
    touch_gesture_gui_stages(
        "gui-stages",
        r#"
Stage("no handler")
local C1 = Far.TouchTap:Connect(function() end)
Stage("a TouchTap handler on Far")
C1:Disconnect()
local C2 = Far2.TouchLongPress:Connect(function() end)
Stage("a TouchLongPress handler on Far2 (another ScreenGui)")
C2:Disconnect()
Stage("disconnected again")
local C3 = Far.TouchSwipe:Connect(function() end)
Stage("a TouchSwipe handler on Far")
C3:Disconnect()
"#,
    );
    touch_gesture_gui_stages(
        "gui-connect",
        r#"
Stage("no handler")
local _ = Far.TouchPinch
Stage("Far.TouchPinch indexed, not connected")
local C = Far.TouchPinch:Connect(function() end)
Stage("Far.TouchPinch connected")
"#,
    );
}

/// Touches that arrive between render steps (timed input, a script's touch after the render step), as the client's
/// ("between": VirtualInputManager from Heartbeat): a gesture a finger's down or lift recognizes (a tap, a pinch's and a pan's
/// End) fires before the next RenderStepped, in the window its TouchStarted / TouchEnded fired in. The Begin and Change
/// lines are a move's and are left out: r-interface takes a move that arrives between frames at the next PreRender step, after
/// RenderStepped, where the client takes it before (r-interface.md IN12e).
#[test]
fn touch_gestures_of_a_lift_between_frames_fire_before_the_render_step() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let client: Vec<String> =
        touch_gesture_client("between").lines().filter(|line| !line.contains(" Begin ") && !line.contains(" Change ")).map(String::from).collect();
    assert_eq!(client.len(), 11);
    let source = r#"
local UIS = game:GetService("UserInputService")
local RunService = game:GetService("RunService")
local R = 0
local Lines = {}
local function L(Text)
	table.insert(Lines, R .. " " .. Text)
end
RunService.RenderStepped:Connect(function()
	R += 1
end)
UIS.TouchStarted:Connect(function(io) L("start " .. io.Position.X) end)
UIS.TouchEnded:Connect(function(io) L("end " .. io.Position.X) end)
UIS.TouchTap:Connect(function(p) L("tap " .. #p) end)
UIS.TouchPinch:Connect(function(_, s, _, st) L("pinch " .. st.Name .. " " .. string.format("%.4g", s)) end)
UIS.TouchPan:Connect(function(_, t, _, st) L("pan " .. st.Name .. " " .. string.format("%g", t.X)) end)
local function Frames(N)
	for _ = 1, N do
		StepDisplay(1 / 60)
	end
	Flush()
end
local KINDS = { [0] = "down", [1] = "move", [2] = "up" }
-- a frame, then the events (the client's job: Heartbeat:Wait(), then VirtualInputManager)
local function At(Events)
	StepDisplay(1 / 60)
	Flush()
	for _, E in Events do
		Dispatch({ type = KINDS[E[2]], x = E[3], y = E[4], button = 1, finger = E[1] })
	end
	Flush()
end
Frames(10)
R = 0
At({ { 1, 0, 100, 100 } })
At({ { 1, 2, 100, 100 } })
Frames(10)
At({ { 1, 0, 300, 300 }, { 2, 0, 360, 300 } })
for I = 1, 3 do
	At({ { 1, 1, 300 - 10 * I, 300 }, { 2, 1, 360 + 10 * I, 300 } })
end
At({ { 1, 2, 270, 300 }, { 2, 2, 390, 300 } })
Frames(10)
At({ { 1, 0, 500, 300 } })
for I = 1, 3 do
	At({ { 1, 1, 500 + 20 * I, 300 } })
end
At({ { 1, 2, 560, 300 } })
Frames(10)
local Got = {}
for _, Line in Lines do
	if not string.find(Line, " Begin ") and not string.find(Line, " Change ") then
		table.insert(Got, Line)
	end
end
local Want = string.split([===[--@CLIENT@]===], "\n")
if table.concat(Got, "\n") ~= table.concat(Want, "\n") then
	error("r-interface:\n" .. table.concat(Got, "\n") .. "\nclient:\n" .. table.concat(Want, "\n"))
end
"#
    .replace("--@CLIENT@", &client.join("\n"));
    run(&lua, &engine, &source);
}

/// ScrollingEnabled false during a touch coast, in a 0.747 touch client (P6c E1 / E2): the coast ends in that frame
/// (GetScrollVelocity reads 0) and stays ended when the frame is enabled again; a spring back is held instead (the
/// replay test above has E3).
#[test]
fn touch_coast_ends_when_scrolling_is_disabled() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let source = format!(
        "{P6C_SCENE}\n{}",
        r##"
Fresh(nil, Vector2.new(0, 1000))
local P = {}
Drag(P, 1, 1, 200, 350, 8, 0, -10, true)
local Rows = Run(P, 40, { [15] = function() S.ScrollingEnabled = false end, [30] = function() S.ScrollingEnabled = true end })
assert(Rows[15].vy ~= 0 and Rows[15].y > Rows[14].y, "coasting before")
for K = 16, 40 do
	assert(Rows[K].vy == 0 and Rows[K].y == Rows[15].y, string.format("row %d: %.4f, v %.4f", K, Rows[K].y, Rows[K].vy))
end
"##
    );
    run(&lua, &engine, &source);
}

// ContextActionService's touch buttons and unbinding (IN4), against client logs: data/studio/touch-buttons.json holds the
// log lines a 0.747 client wrote for the same cases (the sim kit's prelude; frame numbers dropped).

/// The sim kit's logging and helpers, over the test hooks (VirtualInputManager:SendTouchEvent becomes a finger event)
const TOUCH_BUTTON_PRELUDE: &str = r##"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local GuiService = game:GetService("GuiService")
local LogService = game:GetService("LogService")
local CAS = game:GetService("ContextActionService")
local PlayerGui = Players.LocalPlayer:WaitForChild("PlayerGui")
local Log = {}
local Conns = {}
local function fmt(v)
	local k = typeof(v)
	if k == "Vector2" then
		return string.format("(%g,%g)", v.X, v.Y)
	elseif k == "number" then
		return string.format("%g", v)
	elseif k == "EnumItem" then
		return v.Name
	elseif k == "Instance" then
		return v:GetFullName()
	elseif k == "UDim2" then
		return string.format("{%g,%g,%g,%g}", v.X.Scale, v.X.Offset, v.Y.Scale, v.Y.Offset)
	elseif k == "Color3" then
		return string.format("rgb(%d,%d,%d)", math.round(v.R * 255), math.round(v.G * 255), math.round(v.B * 255))
	end
	return tostring(v)
end
local function log(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	table.insert(Log, table.concat(parts, " "))
end
local function frames(n)
	for _ = 1, n or 1 do
		StepDisplay(1 / 60)
		Flush()
	end
	UpdateAll()
end
local function problems(since, width)
	local found = {}
	local hist = LogService:GetLogHistory()
	for i = since + 1, #hist do
		if hist[i].messageType == Enum.MessageType.MessageError or hist[i].messageType == Enum.MessageType.MessageWarning then
			table.insert(found, hist[i].messageType.Name .. " " .. string.sub(hist[i].message, 1, width or 160))
		end
	end
	return found
end
local PROPS = { "Position", "Size", "AbsolutePosition", "AbsoluteSize", "Visible", "ZIndex", "BackgroundTransparency", "Active",
	"Image", "ImageTransparency", "ImageColor3", "ScaleType", "AutoButtonColor", "Text", "Font", "TextSize", "TextColor3",
	"TextTransparency", "TextWrapped", "TextStrokeTransparency", "TextStrokeColor3", "TextXAlignment", "TextYAlignment",
	"Enabled", "ResetOnSpawn", "ZIndexBehavior", "DisplayOrder", "IgnoreGuiInset", "ScreenInsets" }
local function dumpAll(o, depth, out)
	local parts = { o.ClassName, o.Name }
	for _, name in PROPS do
		local ok, v = pcall(function()
			return o[name]
		end)
		if ok and v ~= nil then
			table.insert(parts, name .. "=" .. fmt(v))
		end
	end
	table.insert(out, string.rep("  ", depth) .. table.concat(parts, " "))
	for _, c in o:GetChildren() do
		dumpAll(c, depth + 1, out)
	end
	return out
end
local function startTouchScript() end
local function buttons()
	local root = PlayerGui:FindFirstChild("ContextActionGui")
	if not root then
		return "nogui"
	end
	local frame = root:FindFirstChild("ContextButtonFrame")
	if not frame then
		return "gui,noframe"
	end
	local list = {}
	for _, b in frame:GetChildren() do
		local t = b:FindFirstChild("ActionTitle")
		local i = b:FindFirstChild("ActionIcon")
		table.insert(list, string.format("[%s|%s|%s|%s|%s]", b.Name, t and t.Text or "-", i and i.Image or "-", fmt(b.Position), fmt(b.Size)))
	end
	return "gui " .. #frame:GetChildren() .. " " .. table.concat(list, " ")
end
local function screenPoint(o, dx, dy)
	local c = o.AbsolutePosition + o.AbsoluteSize / 2 + GuiService:GetGuiInset()
	return c.X + (dx or 0), c.Y + (dy or 0)
end
local VIM = {}
function VIM:SendTouchEvent(id, state, x, y)
	Dispatch({ type = if state == 0 then "down" elseif state == 2 then "up" else "move", x = x, y = y, button = 1, finger = id })
end
local function Check(Client)
	for _, c in Conns do
		c:Disconnect()
	end
	local Got = table.concat(Log, "\n")
	if Got == Client then
		return
	end
	local A, B = string.split(Got, "\n"), string.split(Client, "\n")
	for I = 1, math.max(#A, #B) do
		if A[I] ~= B[I] then
			error(`line {I} differs:\n r-interface:    {A[I]}\n client: {B[I]}\n--- r-interface's log:\n{Got}`)
		end
	end
end
"##;

/// The client's log of `case` (data/studio/touch-buttons.json), one string
fn touch_button_client(case: &str) -> String {
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/touch-buttons.json")).expect("touch-buttons.json");
    data[case].as_array().expect(case).iter().map(|line| line.as_str().unwrap()).collect::<Vec<_>>().join("\n")
}

/// Runs a case (the kit prelude + `body`) and checks its log against the client's log of `case`.
fn touch_button_case(lua: &Lua, engine: &Rc<Engine>, case: &str, body: &str) {
    let client = touch_button_client(case);
    assert!(!client.contains("]===]"));
    run(lua, engine, &format!("{TOUCH_BUTTON_PRELUDE}\n{body}\nCheck([===[{client}]===])\n"));
}

fn touch_client(width: f64, height: f64) -> (Lua, Rc<Engine>) {
    start_with(width, height, "play", Some(r_engine::client_profile::DeviceKind::Touch))
}

/// BindAction(..., true) on a touch device makes the client's PlayerGui.ContextActionGui tree: the frame, a button per
/// action with its icon and title, every drawn property and the layout as a 0.747 touch client has them; a bind without a
/// button makes nothing; UnbindAllActions leaves the empty frame.
#[test]
fn touch_buttons_make_the_clients_tree() {
    let (lua, engine) = touch_client(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "tree",
        r##"
local function handler()
	return Enum.ContextActionResult.Sink
end
CAS:BindAction("NoTouch", handler, false, Enum.KeyCode.F1)
frames(3)
log("after a bind without a button", buttons())
CAS:BindAction("Alpha", handler, true, Enum.KeyCode.F2)
CAS:SetTitle("Alpha", "Alpha title that wraps")
CAS:SetImage("Alpha", "rbxasset://textures/ui/GuiImagePlaceholder.png")
CAS:SetDescription("Alpha", "A description")
CAS:BindAction("Beta", handler, true, Enum.KeyCode.F3)
frames(5)
local root = PlayerGui:FindFirstChild("ContextActionGui")
if root then
	for _, line in dumpAll(root, 0, {}) do
		log(line)
	end
end
log("PlayerGui children", #PlayerGui:GetChildren())
for _, c in PlayerGui:GetChildren() do
	log("  ", c.ClassName, c.Name)
end
CAS:UnbindAllActions()
frames(3)
log("after unbind all", buttons())
"##,
    );
}

/// The buttons follow BindAction, SetTitle, SetImage, SetPosition, rebinding, UnbindAction and UnbindAllActions inside
/// the call, take the first free of the seven slots, and SetTitle of an unbound name warns.
#[test]
fn touch_buttons_follow_binds_like_a_client() {
    let (lua, engine) = touch_client(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "timing",
        r##"
local before = #LogService:GetLogHistory()
local function handler()
	return Enum.ContextActionResult.Sink
end
local seen = before
local function step(tag, fn)
	fn()
	log(tag .. " sync", buttons())
	frames(3)
	local hist = #LogService:GetLogHistory()
	for _, line in problems(seen, 300) do
		log("  warning after " .. tag .. ": " .. line)
	end
	seen = hist
end
step("bind A", function() CAS:BindAction("A", handler, true, Enum.KeyCode.F1) end)
step("title A", function() CAS:SetTitle("A", "TitleA") end)
step("image A", function() CAS:SetImage("A", "rbxasset://textures/ui/GuiImagePlaceholder.png") end)
step("position A", function() CAS:SetPosition("A", UDim2.new(0, 10, 0, 20)) end)
step("description A", function() CAS:SetDescription("A", "DescA") end)
step("bind B", function()
	CAS:BindAction("B", handler, true, Enum.KeyCode.F2)
	CAS:SetTitle("B", "TitleB")
end)
step("rebind A touch", function() CAS:BindAction("A", handler, true, Enum.KeyCode.F3) end)
step("title A again", function() CAS:SetTitle("A", "TitleA2") end)
step("rebind A without a button", function() CAS:BindAction("A", handler, false, Enum.KeyCode.F3) end)
step("title unbound", function() CAS:SetTitle("Nope", "x") end)
step("bind C", function() CAS:BindAction("C", handler, true, Enum.KeyCode.F4) end)
step("bind A touch again", function() CAS:BindAction("A", handler, true, Enum.KeyCode.F3) end)
step("unbind B", function() CAS:UnbindAction("B") end)
step("bind D", function()
	CAS:BindAction("D", handler, true, Enum.KeyCode.F5)
	CAS:SetTitle("D", "TitleD")
end)
step("bind E then title and position", function()
	CAS:BindAction("E", handler, true, Enum.KeyCode.F6)
	CAS:SetTitle("E", "TitleE")
	CAS:SetPosition("E", UDim2.new(0.5, 0, 0, 0))
	CAS:SetImage("E", "rbxasset://textures/ui/GuiImagePlaceholder.png")
end)
step("bind at priority F", function() CAS:BindActionAtPriority("F", handler, true, 3000, Enum.KeyCode.F7) end)
step("unbind all", function() CAS:UnbindAllActions() end)
step("bind G after unbind all", function() CAS:BindAction("G", handler, true, Enum.KeyCode.F8) end)
"##,
    );
}

/// A finger on a button: Begin, Change and End for the touch the button took (a later finger takes it over), Cancel
/// for one lifted off it, the pressed image while it is the button's, and every event in the client's order.
#[test]
fn touch_button_presses_match_a_client() {
    let (lua, engine) = touch_client(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "press",
        r##"
startTouchScript()
local result = "Sink"
local lastUis = nil
local function handler(name, state, io)
	log("  handler", name, state.Name, io and io.UserInputType.Name or "nil", io and io.UserInputState.Name or "-",
		io and string.format("(%g,%g)", io.Position.X, io.Position.Y) or "-", "sameAsUIS", io == lastUis)
	return Enum.ContextActionResult[result]
end
for _, ev in { "InputBegan", "InputChanged", "InputEnded", "TouchStarted", "TouchMoved", "TouchEnded" } do
	table.insert(Conns, UIS[ev]:Connect(function(io, processed)
		lastUis = io
		log("  UIS." .. ev, io.UserInputType.Name, io.UserInputState.Name, "processed", processed)
	end))
end
CAS:BindAction("Solo", handler, true, Enum.KeyCode.F1)
CAS:SetTitle("Solo", "Solo")
CAS:SetImage("Solo", "rbxasset://textures/ui/GuiImagePlaceholder.png")
frames(5)
local button
for _, b in PlayerGui.ContextActionGui.ContextButtonFrame:GetChildren() do
	button = b
end
for _, ev in { "InputBegan", "InputChanged", "InputEnded", "MouseButton1Down", "MouseButton1Up", "Activated", "MouseButton1Click" } do
	table.insert(Conns, button[ev]:Connect(function(io)
		log("  button." .. ev, typeof(io) == "Instance" and io.UserInputState.Name or "")
	end))
end
local function look(tag)
	local icon, title = button:FindFirstChild("ActionIcon"), button:FindFirstChild("ActionTitle")
	log(tag, "Image", button.Image, "ImageColor3", button.ImageColor3, "ImageTransparency", button.ImageTransparency,
		"GuiState", button.GuiState, "Size", button.Size, "icon", icon and icon.ImageColor3, icon and icon.ImageTransparency,
		"title", title and title.TextColor3, title and title.TextTransparency)
end
local function send(id, state, x, y, tag)
	log(tag, string.format("finger %d %s (%g,%g)", id, state, x, y))
	VIM:SendTouchEvent(id, ({ Begin = 0, Change = 1, End = 2 })[state], x, y)
	frames(2)
end
local cx, cy = screenPoint(button)
cx, cy = math.floor(cx), math.floor(cy)
look("rest")
send(1, "Begin", cx, cy, "a down")
look("a held 2")
frames(3)
look("a held 5")
send(1, "Change", cx + 5, cy + 5, "a move within")
look("a after move within")
send(1, "Change", cx + 80, cy, "a move off")
look("a off")
send(1, "Change", cx + 2, cy + 2, "a back on")
look("a back on")
send(1, "End", cx + 2, cy + 2, "a up on")
look("a after up")
frames(5)
send(2, "Begin", cx - 100, cy, "b down off")
send(2, "Change", cx, cy, "b move onto")
look("b on")
send(2, "End", cx, cy, "b up on")
frames(5)
send(3, "Begin", cx, cy, "c down on")
send(3, "Change", cx + 80, cy, "c move off")
send(3, "End", cx + 80, cy, "c up off")
look("c after")
frames(5)
send(4, "Begin", cx - 5, cy, "d first down")
send(5, "Begin", cx + 5, cy, "d second down")
look("d both")
send(5, "End", cx + 5, cy, "d second up")
look("d first still")
send(4, "End", cx - 5, cy, "d first up")
frames(5)
result = "Pass"
send(6, "Begin", cx, cy, "e pass down")
send(6, "End", cx, cy, "e pass up")
result = "Sink"
frames(5)
log("f tap")
VIM:SendTouchEvent(7, 0, cx, cy)
VIM:SendTouchEvent(7, 2, cx, cy)
frames(3)
look("f after")
CAS:UnbindAllActions()
"##,
    );
}

/// Where the handler runs among one touch's events: after the button's own connections, between UserInputService
/// connections made after and before the button (the core script's are made with it), and an UnbindAction while the
/// finger holds it (Cancel with a new InputObject, then nothing). (The client's case had a full-screen Frame in a lower
/// ScreenGui under the button; what it got is left out here: notes/interaction.md "Touch buttons", stacked objects.)
#[test]
fn touch_button_events_run_in_the_clients_order() {
    let (lua, engine) = touch_client(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "order",
        r##"
startTouchScript()
table.insert(Conns, UIS.InputBegan:Connect(function(io, p)
	log("  UIS.InputBegan(early)", io.UserInputState.Name, p)
end))
table.insert(Conns, UIS.InputEnded:Connect(function(io, p)
	log("  UIS.InputEnded(early)", io.UserInputState.Name, p)
end))
table.insert(Conns, UIS.InputChanged:Connect(function(io, p)
	log("  UIS.InputChanged(early)", io.UserInputState.Name, p)
end))
local current
local function handler(name, state, io)
	log("  handler", name, state.Name, io and io.UserInputState.Name or "-", "same", io == current)
	return Enum.ContextActionResult.Sink
end
CAS:BindAction("One", handler, true, Enum.KeyCode.F1)
frames(3)
local button = PlayerGui.ContextActionGui.ContextButtonFrame:GetChildren()[1]
for _, ev in { "InputBegan", "InputChanged", "InputEnded", "MouseButton1Down", "MouseButton1Up", "Activated", "MouseButton1Click", "MouseEnter", "MouseLeave" } do
	table.insert(Conns, button[ev]:Connect(function(io)
		if ev == "InputBegan" and io.UserInputState == Enum.UserInputState.Begin then
			current = io
		end
		log("  button." .. ev, typeof(io) == "Instance" and io.UserInputState.Name or "")
	end))
end
table.insert(Conns, UIS.InputBegan:Connect(function(io, p)
	log("  UIS.InputBegan(late)", io.UserInputState.Name, p)
end))
table.insert(Conns, UIS.InputEnded:Connect(function(io, p)
	log("  UIS.InputEnded(late)", io.UserInputState.Name, p)
end))
table.insert(Conns, UIS.TouchEnded:Connect(function(io, p)
	log("  UIS.TouchEnded(late)", io.UserInputState.Name, p)
end))
local cx, cy = screenPoint(button)
cx, cy = math.floor(cx), math.floor(cy)
local function send(id, state, x, y, tag)
	log(tag)
	VIM:SendTouchEvent(id, ({ Begin = 0, Change = 1, End = 2 })[state], x, y)
	frames(2)
end
send(1, "Begin", cx, cy, "A down on")
send(1, "Change", cx + 3, cy, "A move within")
send(1, "End", cx + 3, cy, "A up on")
frames(3)
send(2, "Begin", cx, cy, "B down on")
send(2, "Change", cx + 90, cy, "B move off")
send(2, "Change", cx + 2, cy, "B back on")
send(2, "Change", cx + 4, cy, "B move within after back on")
send(2, "End", cx + 4, cy, "B up on")
frames(3)
send(3, "Begin", cx, cy, "C down on")
send(3, "Change", cx + 90, cy, "C move off")
send(3, "End", cx + 90, cy, "C up off")
frames(3)
send(4, "Begin", cx - 4, cy, "D first down")
send(5, "Begin", cx + 4, cy, "D second down")
send(4, "Change", cx - 90, cy, "D first moves off")
send(4, "End", cx - 90, cy, "D first up off")
send(5, "End", cx + 4, cy, "D second up on")
frames(3)
send(6, "Begin", cx, cy, "E down on")
CAS:UnbindAction("One")
log("E unbound while held")
frames(2)
send(6, "End", cx, cy, "E up")
CAS:UnbindAllActions()
"##,
    );
}

/// A change of GuiService.TouchControlsEnabled or UserInputService.ModalEnabled shows or hides the frame inside the
/// assignment, the last change deciding; an
/// eighth button is refused with the client's warning and gets none when a slot frees, the next bind takes the freed
/// slot, and a slot moved by SetPosition is freed by its unbind.
#[test]
fn touch_buttons_hide_and_cap_like_a_client() {
    let (lua, engine) = touch_client(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "extra",
        r##"
startTouchScript()
local before = #LogService:GetLogHistory()
local function handler()
	return Enum.ContextActionResult.Sink
end
CAS:BindAction("One", handler, true, Enum.KeyCode.F1)
local frame = PlayerGui.ContextActionGui.ContextButtonFrame
GuiService.TouchControlsEnabled = false
log("TouchControlsEnabled false: sync", frame.Visible)
GuiService.TouchControlsEnabled = true
log("TouchControlsEnabled true: sync", frame.Visible)
UIS.ModalEnabled = true
log("ModalEnabled true: sync", frame.Visible)
GuiService.TouchControlsEnabled = false
UIS.ModalEnabled = false
log("both: TouchControlsEnabled false, ModalEnabled false: sync", frame.Visible)
GuiService.TouchControlsEnabled = true
log("TouchControlsEnabled true again: sync", frame.Visible)
CAS:UnbindAllActions()
frames(2)
GuiService.TouchControlsEnabled = false
frames(1)
CAS:BindAction("Hidden", handler, true, Enum.KeyCode.F1)
log("bind while TouchControlsEnabled false", buttons(), "visible", frame.Visible)
GuiService.TouchControlsEnabled = true
CAS:UnbindAllActions()
frames(2)
for i = 1, 8 do
	CAS:BindAction("Slot" .. i, handler, true, Enum.KeyCode.F1)
	CAS:SetTitle("Slot" .. i, tostring(i))
end
log("eight", buttons())
CAS:UnbindAction("Slot1")
log("unbind Slot1", buttons())
CAS:SetTitle("Slot8", "8again")
log("title Slot8 after a slot freed", buttons())
CAS:BindAction("Late", handler, true, Enum.KeyCode.F2)
CAS:SetTitle("Late", "late")
log("bind Late", buttons())
CAS:SetPosition("Slot2", UDim2.fromOffset(5, 5))
CAS:UnbindAction("Slot2")
CAS:BindAction("Later", handler, true, Enum.KeyCode.F3)
CAS:SetTitle("Later", "later")
log("moved Slot2 unbound, bind Later", buttons())
CAS:BindAction("Slot8", handler, true, Enum.KeyCode.F1)
CAS:SetTitle("Slot8", "8rebound")
log("rebind Slot8 when full", buttons())
frames(3)
for _, line in problems(before, 300) do
	log("  " .. line)
end
CAS:UnbindAllActions()
"##,
    );
}

/// A desktop client's first mouse move is a UserInputService.InputChanged in state Change, and fires no LastInputTypeChanged:
/// GetLastInputType already reads MouseMovement (0.747 clients, data/studio/play/input/mouse-buttons.json and wheel.json).
/// Edit mode (unmeasured here) is left as it was: it starts at Focus, so its first move still changes the type, and begins. A move
/// back in after the pointer left begins in both, as the leave ended it (unmeasured too).
#[test]
fn a_first_mouse_move_is_a_change_like_a_client() {
    let body = r##"
local UIS = game:GetService("UserInputService")
local Log = {}
UIS.InputBegan:Connect(function(io) table.insert(Log, `began {io.UserInputType.Name} {io.UserInputState.Name}`) end)
UIS.InputChanged:Connect(function(io) table.insert(Log, `changed {io.UserInputType.Name} {io.UserInputState.Name}`) end)
UIS.LastInputTypeChanged:Connect(function(t) table.insert(Log, `last {t.Name}`) end)
Dispatch({ type = "move", x = 400, y = 300 })
StepDisplay(1 / 60)
Flush()
local Joined = table.concat(Log, ", ")
assert(Joined == Expected, Joined)
table.clear(Log)
Dispatch({ type = "wheel", x = 400, y = 300, notches = 1 })
StepDisplay(1 / 60)
Flush()
Joined = table.concat(Log, ", ")
assert(Joined == "last MouseWheel, changed MouseWheel Change", Joined)
Dispatch({ type = "leave" })
StepDisplay(1 / 60)
Flush()
table.clear(Log)
Dispatch({ type = "move", x = 410, y = 300 })
StepDisplay(1 / 60)
Flush()
Dispatch({ type = "move", x = 420, y = 300 })
StepDisplay(1 / 60)
Flush()
Joined = table.concat(Log, ", ")
assert(Joined == "last MouseMovement, began MouseMovement Begin, changed MouseMovement Change", Joined)
"##;
    let (lua, engine) = start_with(1280.0, 720.0, "play", None);
    run(&lua, &engine, &format!("local Expected = \"changed MouseMovement Change\"\n{body}"));
    let (lua, engine) = start(1280.0, 720.0);
    run(&lua, &engine, &format!("local Expected = \"last MouseMovement, began MouseMovement Begin\"\n{body}"));
}

/// UserInputService.PreferredInput and the touch buttons after a keyboard key, as 0.747 clients show them (U14, IN4b;
/// VirtualInputManager input in touch, touch-and-keyboard and desktop sim clients, each finding in two sessions or more:
/// parity-backlog probe U14 cases in4c, in4d). The first key turns PreferredInput KeyboardAndMouse right after
/// LastInputTypeChanged and before UserInputService.InputBegan; the core script's frame hides with it and stays hidden:
/// later touches leave PreferredInput (and so the buttons) as they are, as do writes of TouchControlsEnabled. A tap, mouse
/// button 2 and the wheel before the key change nothing. A gamepad device's key turns it KeyboardAndMouse too. The first
/// tap fires no LastInputTypeChanged, as the device already starts on Touch (play recording Input/touch, two takes).
#[test]
fn touch_buttons_hide_for_good_at_a_key_like_a_client() {
    let body = r##"
local Events = {}
CAS:BindAction("One", function() return Enum.ContextActionResult.Pass end, true, Enum.KeyCode.F1)
local frame = PlayerGui.ContextActionGui.ContextButtonFrame
UIS.LastInputTypeChanged:Connect(function(t) table.insert(Events, "last " .. t.Name) end)
UIS:GetPropertyChangedSignal("PreferredInput"):Connect(function() table.insert(Events, "preferred " .. UIS.PreferredInput.Name) end)
frame:GetPropertyChangedSignal("Visible"):Connect(function() table.insert(Events, "visible " .. tostring(frame.Visible)) end)
UIS.InputBegan:Connect(function(io) table.insert(Events, "began " .. io.UserInputType.Name) end)
local function step(label, events, expected, preferred, visible)
	for _, e in events do
		Dispatch(e)
		frames(1)
	end
	frames(2)
	local got = table.concat(Events, ", ")
	table.clear(Events)
	assert(got == expected, label .. ": " .. got)
	assert(UIS.PreferredInput.Name == preferred, label .. ": PreferredInput " .. UIS.PreferredInput.Name)
	assert(frame.Visible == visible, label .. ": Visible " .. tostring(frame.Visible))
end
assert(UIS.PreferredInput == Enum.PreferredInput.Touch and frame.Visible, "a touch device starts with Touch and the buttons shown")
step("a tap", { { type = "down", x = 50, y = 50, button = 1 }, { type = "up", x = 50, y = 50, button = 1 } }, "began Touch", "Touch", true)
step("button 2", { { type = "down", x = 60, y = 60, button = 2 }, { type = "up", x = 60, y = 60, button = 2 } }, "last MouseButton2, began MouseButton2", "Touch", true)
step("the wheel", { { type = "wheel", x = 60, y = 60, notches = -1 } }, "last MouseWheel", "Touch", true)
step("a key", { { type = "key", key = "Q", down = true }, { type = "key", key = "Q", down = false } }, "last Keyboard, preferred KeyboardAndMouse, visible false, began Keyboard", "KeyboardAndMouse", false)
step("a tap after the key", { { type = "down", x = 50, y = 50, button = 1 }, { type = "up", x = 50, y = 50, button = 1 } }, "last Touch, began Touch", "KeyboardAndMouse", false)
GuiService.TouchControlsEnabled = false
GuiService.TouchControlsEnabled = true
step("TouchControlsEnabled written", {}, "", "KeyboardAndMouse", false)
step("a second key", { { type = "key", key = "E", down = true }, { type = "key", key = "E", down = false } }, "last Keyboard, began Keyboard", "KeyboardAndMouse", false)
CAS:UnbindAllActions()
"##;
    let (lua, engine) = touch_client(800.0, 600.0);
    run(&lua, &engine, &format!("{TOUCH_BUTTON_PRELUDE}\n{body}"));
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Gamepad));
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Changes = {}
UIS:GetPropertyChangedSignal("PreferredInput"):Connect(function() table.insert(Changes, UIS.PreferredInput.Name) end)
assert(UIS.PreferredInput == Enum.PreferredInput.Gamepad, "a gamepad device starts with Gamepad")
Dispatch({ type = "key", key = "ButtonA", down = true })
Dispatch({ type = "key", key = "ButtonA", down = false })
StepDisplay(1 / 60)
Flush()
assert(#Changes == 0 and UIS.PreferredInput == Enum.PreferredInput.Gamepad, "a pad's button leaves Gamepad")
Dispatch({ type = "key", key = "Q", down = true })
StepDisplay(1 / 60)
Flush()
assert(table.concat(Changes, ",") == "KeyboardAndMouse" and UIS.PreferredInput == Enum.PreferredInput.KeyboardAndMouse, "a key: " .. table.concat(Changes, ","))
"##,
    );
}

/// A client starts on its device's last input type, so a first input of that type is no change: a touch client's first
/// tap fires UserInputService.InputBegan with no LastInputTypeChanged before it (0.747 client, data/studio/play/input/
/// touch.json, two takes), and a desktop play client's first mouse move fires none (data/studio/play/input/
/// mouse-buttons.json). A second type still fires it. (Only LastInputTypeChanged is checked for the move, so the test
/// holds whichever UserInputService event a first move fires.)
#[test]
fn a_first_input_of_the_devices_type_fires_no_last_input_type_change() {
    let body = r##"
local UIS = game:GetService("UserInputService")
local Events = {}
UIS.LastInputTypeChanged:Connect(function(t) table.insert(Events, "last " .. t.Name) end)
UIS.InputBegan:Connect(function(io) table.insert(Events, "began " .. io.UserInputType.Name) end)
local function step(label, events, expected)
	for _, e in events do
		Dispatch(e)
		StepDisplay(1 / 60)
		Flush()
	end
	local got = table.concat(Events, ", ")
	table.clear(Events)
	assert(got == expected, label .. ": " .. got)
end
"##;
    let (lua, engine) = touch_client(800.0, 600.0);
    run(
        &lua,
        &engine,
        &format!(
            r##"{body}
assert(UIS:GetLastInputType() == Enum.UserInputType.Touch, "a touch client starts on Touch")
step("a tap", {{ {{ type = "down", x = 50, y = 50, button = 1 }}, {{ type = "up", x = 50, y = 50, button = 1 }} }}, "began Touch")
assert(UIS:GetLastInputType() == Enum.UserInputType.Touch, "still Touch")
step("a key", {{ {{ type = "key", key = "Q", down = true }}, {{ type = "key", key = "Q", down = false }} }}, "last Keyboard, began Keyboard")
"##
        ),
    );
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Last = {}
UIS.LastInputTypeChanged:Connect(function(t) table.insert(Last, t.Name) end)
local function step(label, events, expected)
	for _, e in events do
		Dispatch(e)
		StepDisplay(1 / 60)
		Flush()
	end
	local got = table.concat(Last, ", ")
	table.clear(Last)
	assert(got == expected, label .. ": last " .. got)
end
assert(UIS:GetLastInputType() == Enum.UserInputType.MouseMovement, "a desktop client starts on MouseMovement")
step("a move", { { type = "move", x = 50, y = 50 } }, "")
assert(UIS:GetLastInputType() == Enum.UserInputType.MouseMovement, "still MouseMovement")
step("a key", { { type = "key", key = "Q", down = true }, { type = "key", key = "Q", down = false } }, "Keyboard")
"##,
    );
}

/// The button size and the frame against the screen below the top bar inset: 35 x 35 at 320 px or less, else 45 x 45
/// (measured twice at 800x320 / 800x321 without an inset and 800x378 / 800x379 with the 58 px top bar).
#[test]
fn touch_buttons_shrink_on_short_screens_like_a_client() {
    for (height, inset, client) in [
        (320.0, None, "frame (560,160) (240,160) button {0,35,0,35} (683,230) (35,35)"),
        (321.0, None, "frame (560,160.5) (240,160.5) button {0,45,0,45} (683,230.5) (45,45)"),
        (378.0, Some(58.0), "frame (560,160) (240,160) button {0,35,0,35} (683,230) (35,35)"),
        (379.0, Some(58.0), "frame (560,160.5) (240,160.5) button {0,45,0,45} (683,230.5) (45,45)"),
    ] {
        let mut options = crate::engine::options();
        options.profile.device.viewport = Some((800.0, height));
        options.profile.device.kind = Some(r_engine::client_profile::DeviceKind::Touch);
        options.profile.device.topbar_inset = inset;
        options.mode = "play".into();
        let engine = crate::engine::new_engine(options).expect("engine");
        let lua = Lua::new();
        crate::engine::start_for_test(&lua, &engine).expect("start");
        engine.state.borrow_mut().sched.set_main_thread(&lua.current_thread());
        run(
            &lua,
            &engine,
            &format!(
                r##"{TOUCH_BUTTON_PRELUDE}
CAS:BindAction("One", function() end, true, Enum.KeyCode.F1)
CAS:SetTitle("One", "One")
frames(5)
local frame = PlayerGui.ContextActionGui.ContextButtonFrame
local button = frame:GetChildren()[1]
log("frame", frame.AbsolutePosition, frame.AbsoluteSize, "button", button.Size, button.AbsolutePosition, button.AbsoluteSize)
Check([===[{client}]===])
"##
            ),
        );
    }
}

/// UnbindAction calls the handler with Cancel and a new InputObject inside the call, a rebind calls the old handler that
/// way twice, UnbindAllActions calls none (a desktop client; touch clients do the same).
#[test]
fn unbinding_cancels_like_a_client() {
    let (lua, engine) = start(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "cancel",
        r##"
local seenIo = {}
local function make(tag, yields)
	return function(name, state, io)
		local fresh = io and not seenIo[io]
		if io then
			seenIo[io] = true
		end
		log("  handler", tag, name, state.Name, io and io.UserInputType.Name or "-", io and io.UserInputState.Name or "-",
			"fresh io", fresh, "pos", io and fmt(io.Position) or "-", "delta", io and fmt(io.Delta) or "-")
		if yields then
			task.wait()
			log("  handler", tag, "resumed")
		end
		return Enum.ContextActionResult.Sink
	end
end
CAS:BindAction("A", make("a1"), false, Enum.KeyCode.F1)
log("unbind A: before")
CAS:UnbindAction("A")
log("unbind A: after")
frames(2)
CAS:BindAction("B", make("b1"), false, Enum.KeyCode.F2)
log("rebind B: before")
CAS:BindAction("B", make("b2"), false, Enum.KeyCode.F2)
log("rebind B: after")
frames(2)
log("rebind B again: before")
CAS:BindAction("B", make("b3"), false, Enum.KeyCode.F2)
log("rebind B again: after")
frames(2)
log("unbind B: before")
CAS:UnbindAction("B")
log("unbind B: after")
frames(2)
CAS:BindActionAtPriority("C", make("c1"), false, 100, Enum.KeyCode.F3)
log("rebind C at priority: before")
CAS:BindActionAtPriority("C", make("c2"), false, 200, Enum.KeyCode.F3)
log("rebind C at priority: after")
frames(2)
CAS:BindAction("C", make("c3"), false, Enum.KeyCode.F3)
log("rebind C plain: after")
frames(2)
CAS:UnbindAction("C")
frames(2)
CAS:BindAction("Y", make("y1", true), false, Enum.KeyCode.F4)
log("unbind yielding Y: before")
CAS:UnbindAction("Y")
log("unbind yielding Y: after")
frames(3)
CAS:BindAction("Z", make("z1"), true, Enum.KeyCode.F5)
log("rebind Z without button: before")
CAS:BindAction("Z", make("z2"), false, Enum.KeyCode.F5)
log("rebind Z without button: after")
frames(2)
CAS:UnbindAllActions()
frames(2)
log("unbind all done")
"##,
    );
}

/// SetTitle / SetImage / SetDescription / SetPosition / GetButton of a name that is not bound warn as a client does
/// (UnbindAction of one does not); GetButton returns nil on a desktop client (a touch-screen client returns the button:
/// get_button_returns_the_touch_button_like_a_client).
#[test]
fn unbound_setters_warn_like_a_client() {
    let (lua, engine) = start(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "unbound",
        r##"
local before = #LogService:GetLogHistory()
local seen = before
local function step(tag, fn)
	local ok, err = pcall(fn)
	frames(2)
	local hist = #LogService:GetLogHistory()
	local found = problems(seen, 300)
	log(tag, ok, tostring(err), "warnings", #found)
	for _, line in found do
		log("  " .. line)
	end
	seen = hist
end
local function handler()
	return Enum.ContextActionResult.Sink
end
step("SetTitle unbound", function() CAS:SetTitle("Nope", "x") end)
step("SetImage unbound", function() CAS:SetImage("Nope", "x") end)
step("SetDescription unbound", function() CAS:SetDescription("Nope", "x") end)
step("SetPosition unbound", function() CAS:SetPosition("Nope", UDim2.new()) end)
step("UnbindAction unbound", function() CAS:UnbindAction("Nope") end)
CAS:BindAction("Plain", handler, false, Enum.KeyCode.F1)
step("SetTitle no button", function() CAS:SetTitle("Plain", "x") end)
step("SetImage no button", function() CAS:SetImage("Plain", "x") end)
step("SetDescription no button", function() CAS:SetDescription("Plain", "x") end)
step("SetPosition no button", function() CAS:SetPosition("Plain", UDim2.new()) end)
CAS:BindAction("Touchy", handler, true, Enum.KeyCode.F2)
step("SetTitle button", function() CAS:SetTitle("Touchy", "x") end)
step("SetImage button", function() CAS:SetImage("Touchy", "x") end)
step("SetDescription button", function() CAS:SetDescription("Touchy", "x") end)
step("SetPosition button", function() CAS:SetPosition("Touchy", UDim2.new()) end)
step("GetButton button", function() log("GetButton", tostring(CAS:GetButton("Touchy"))) end)
step("GetButton unbound", function() log("GetButton", tostring(CAS:GetButton("Nope"))) end)
CAS:UnbindAllActions()
"##,
    );
}

/// GetButton on a touch device returns the action's button at once, as a touch-screen client running ContextActionTouch
/// does (IN4d): the same instance after setters, while hidden, in the handler, after a script destroyed or moved it; nil
/// without a button, without a free slot and after a rebind without one; a name not bound warns.
#[test]
fn get_button_returns_the_touch_button_like_a_client() {
    let (lua, engine) = touch_client(800.0, 600.0);
    touch_button_case(
        &lua,
        &engine,
        "getbutton",
        r##"
local Frame = 0
local since = #LogService:GetLogHistory()
local function warnings()
	frames(2)
	local found = problems(since)
	since = #LogService:GetLogHistory()
	return #found == 0 and "no warning" or table.concat(found, " | ")
end
local Last = {}
local function name(o)
	if typeof(o) ~= "Instance" then
		return tostring(o)
	end
	return o:GetFullName() .. (o.Parent and "" or " (no parent)")
end
local function get(label, action)
	local state, value = "pending", nil
	task.spawn(function()
		local ok, res = pcall(function()
			return CAS:GetButton(action)
		end)
		state = ok and "done" or "error"
		value = res
	end)
	local extra = ""
	if typeof(value) == "Instance" then
		extra = string.format(" same-as-last=%s", tostring(Last[action] == value))
		Last[action] = value
		local frame = PlayerGui:FindFirstChild("ContextActionGui") and PlayerGui.ContextActionGui:FindFirstChild("ContextButtonFrame")
		extra ..= string.format(" in-frame=%s pos=%s title=%s", tostring(frame ~= nil and value.Parent == frame), fmt(value.Position),
			value:FindFirstChild("ActionTitle") and value.ActionTitle.Text or "-")
	end
	log(label, state, state ~= "pending" and "at once" or "pending", name(value) .. extra, warnings())
end
local function count()
	local frame = PlayerGui:FindFirstChild("ContextActionGui") and PlayerGui.ContextActionGui:FindFirstChild("ContextButtonFrame")
	return frame and #frame:GetChildren() or 0
end
local function handler()
	return Enum.ContextActionResult.Pass
end
log("-- bound with a button")
CAS:BindAction("A", handler, true, Enum.KeyCode.E)
get("A (button)", "A")
get("A again", "A")
log("-- bound without a button")
CAS:BindAction("B", handler, false, Enum.KeyCode.F)
get("B (no button)", "B")
log("-- a name never bound")
get("Nope", "Nope")
log("-- setters")
CAS:SetTitle("A", "Go")
CAS:SetImage("A", "rbxassetid://1")
CAS:SetPosition("A", UDim2.fromOffset(10, 20))
get("A after setters", "A")
log("-- rebound with a button")
CAS:BindAction("A", handler, true, Enum.KeyCode.E)
get("A rebound", "A")
log("-- rebound without a button")
CAS:BindAction("A", handler, false, Enum.KeyCode.E)
get("A rebound without", "A")
log("-- bound at a priority with a button")
CAS:BindActionAtPriority("P", handler, true, 3000, Enum.KeyCode.G)
get("P (priority)", "P")
log("-- the button destroyed by a script")
CAS:BindAction("D", handler, true, Enum.KeyCode.H)
local d = CAS:GetButton("D")
log("D button", name(d), warnings())
d:Destroy()
get("D after Destroy", "D")
log("-- the button renamed and moved by a script")
CAS:BindAction("R", handler, true, Enum.KeyCode.J)
local r = CAS:GetButton("R")
r.Name = "Renamed"
r.Parent = PlayerGui.ContextActionGui
get("R moved", "R")
CAS:UnbindAction("D")
CAS:UnbindAction("R")
log("-- touch controls hidden")
GuiService.TouchControlsEnabled = false
frames(2)
get("P hidden", "P")
GuiService.TouchControlsEnabled = true
frames(2)
log("-- seven buttons, then an eighth")
for i = 1, 7 do
	CAS:BindAction("C" .. i, handler, true, Enum.KeyCode.One)
end
log("buttons", count(), warnings())
get("C7", "C7")
get("C8 not bound yet", "C8")
CAS:BindAction("C8", handler, true, Enum.KeyCode.Two)
log("buttons", count(), warnings())
get("C8 (no slot)", "C8")
CAS:UnbindAction("C1")
get("C1 unbound", "C1")
CAS:BindAction("C9", handler, true, Enum.KeyCode.Three)
get("C9 (freed slot)", "C9")
log("-- UnbindAllActions")
CAS:UnbindAllActions()
get("C2 after UnbindAllActions", "C2")
log("buttons", count(), warnings())
log("-- inside the handler")
CAS:BindAction("H", function(n, state)
	if state == Enum.UserInputState.Begin then
		log("handler GetButton", name(CAS:GetButton("H")))
	end
	return Enum.ContextActionResult.Pass
end, true, Enum.KeyCode.K)
local h = CAS:GetButton("H")
local x, y = screenPoint(h)
VIM:SendTouchEvent(1, 0, x, y)
frames(2)
VIM:SendTouchEvent(1, 2, x, y)
frames(2)
log("after the tap", warnings())
CAS:UnbindAllActions()
frames(2)
"##,
    );
}

/// The core script makes its ContextActionGui once, as a 0.747 touch client's does (U16, parity-backlog probe U16
/// jobs/respawn.luau case 10, two sessions): a game that destroys it gets no other, a later bind's button goes into the
/// destroyed frame (nothing shows) and GetButton returns it there; unbinding still cancels.
#[test]
fn touch_buttons_gui_is_made_once_like_a_client() {
    let (lua, engine) = touch_client(800.0, 600.0);
    let body = r##"
local function handler(name, state)
	log("handler", name, state.Name)
	return Enum.ContextActionResult.Sink
end
CAS:BindAction("A", handler, true, Enum.KeyCode.Q)
frames(2)
log("bound", buttons())
CAS:UnbindAction("A")
PlayerGui.ContextActionGui:Destroy()
frames(2)
CAS:BindAction("B", handler, true, Enum.KeyCode.T)
frames(2)
log("after destroy", buttons())
local b = CAS:GetButton("B")
log("GetButton B", b:GetFullName(), "parent", b.Parent.Name, "in data model", b:IsDescendantOf(game))
CAS:UnbindAction("B")
frames(2)
log("after unbind", buttons())
"##;
    let client = "bound gui 1 [ContextActionButton|||{0,123,0,70}|{0,45,0,45}]
handler A Cancel
after destroy nogui
GetButton B ContextButtonFrame.ContextActionButton parent ContextButtonFrame in data model false
handler B Cancel
after unbind nogui";
    run(&lua, &engine, &format!("{TOUCH_BUTTON_PRELUDE}\n{body}\nCheck([===[{client}]===])\n"));
}

/// The respawn probe's lines as the client's are kept (parity-backlog probe U16 expect.mjs `normalize`, which made
/// data/studio/touch-respawn.json): no frame or instance numbers; without the PlayerGui's children (a client's PlayerModule
/// makes a TouchGui), the scripts' heartbeats, the mid-respawn snapshots and events, the character script's start lines and
/// GetBoundActionInfo (stackOrder counts the client's PlayerModule's bindings)
fn respawn_lines(output: &[String]) -> Vec<String> {
    let numbered = |line: &str, prefix: &str| -> Option<usize> {
        let rest = line.strip_prefix(prefix)?;
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        (digits > 0 && rest[digits..].starts_with(' ')).then(|| line.len() - rest.len() + digits + 1)
    };
    let mut out = Vec::new();
    for line in output {
        let mut line = match numbered(line, "f") {
            Some(cut) => line[cut..].to_string(),
            None => line.clone(),
        };
        if let Some(at) = line.find("[char] f")
            && let Some(cut) = numbered(&line[at + 7..], "f")
        {
            line.replace_range(at + 7..at + 7 + cut, "");
        }
        while let Some(at) = line.find('#').filter(|&at| line[at + 1..].starts_with(|c: char| c.is_ascii_digit())) {
            let digits = line[at + 1..].chars().take_while(char::is_ascii_digit).count();
            line.replace_range(at..at + 1 + digits, "");
        }
        let dropped = ["PlayerGui:", "beats:", "PlayerGui added", "PlayerGui removed", "ContextActionTouch running", "[char] char script"];
        let trimmed = line.trim_start();
        if line.trim().is_empty()
            || dropped.iter().any(|word| line.contains(word))
            || line.starts_with("info ")
            || line.starts_with("CharacterAdded")
            || line.starts_with("CharacterRemoving")
            || line.starts_with("after load")
            || trimmed.starts_with("at added")
            || trimmed.starts_with("at removing")
        {
            continue;
        }
        out.push(line.trim_end().to_string());
    }
    out
}

/// Touch buttons through respawns as a 0.747 touch client keeps them (U16: parity-backlog probe U16 jobs/respawn.luau, three
/// sessions alike, Immediate and Deferred signals; data/studio/touch-respawn): a loopback run whose server loads the character
/// again, dead and alive, a character script binding an action. The ContextActionGui and every button stay through a respawn; the
/// old character's script stops (its handler gets no Cancel) and its binding stays, button and all, until the new character's
/// script binds the name again, its button at the first free slot; a binding made in CharacterAdded comes before that one; a
/// game that destroys the ContextActionGui gets no other.
#[test]
fn touch_buttons_stay_through_respawns_like_a_client() {
    let repo = crate::engine::default_repo();
    let dir = repo.join("data/studio/touch-respawn");
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let mount = format!("StarterPlayer/StarterCharacterScripts/U16Char={}", path("character.client.luau"));
    let args: Vec<String> = [
        "--repo", &repo.to_string_lossy(), "--fixture", &path("respawn.luau"), "--viewport", "1280x720", "--time", "8", "--no-snapshots", "--mode", "play",
        "--device", "touch", "--run-context", "loopback", "--server-harness", &path("server.luau"), "--mount", &mount,
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    let scene = crate::engine::cli::run_once(&crate::engine::cli::parse(&args).unwrap()).unwrap().scene;
    let output: Vec<String> = scene["diagnostics"]["output"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|line| line["message"].as_str()?.strip_prefix("U16|").map(str::to_string))
        .collect();
    assert_eq!(output.last().map(String::as_str), Some("done"), "{output:#?}");
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/touch-respawn.json")).unwrap();
    let client: Vec<String> = data["respawn"].as_array().unwrap().iter().map(|line| line.as_str().unwrap().to_string()).collect();
    let mut got = respawn_lines(&output);
    got.retain(|line| line != "done");
    assert_eq!(got, client, "r-interface's log:\n{}", output.join("\n"));
}

/// The ContextActionGui is drawn with the story (export.rs drawn_roots): a scene of a touch device's story gets the
/// buttons' layer in the PlayerGui pass, above a play run's story (in the PlayerGui too, it came in first); a desktop's
/// gets none. The story gui goes where a run mounts one (story.rs story_container), not into a CoreGui a play run's
/// scripts do not get.
#[test]
fn touch_buttons_are_exported_with_the_story() {
    for (touch, layers) in [(true, 2), (false, 1)] {
        let (lua, engine) = if touch { touch_client(800.0, 600.0) } else { start(800.0, 600.0) };
        run(&lua, &engine, r##"local Gui = Instance.new("ScreenGui") Gui.Name = "Story" Gui.Parent = game:GetService("ReplicatedStorage")"##);
        let storage = crate::engine::services::get_service(&engine, engine.world().game, "ReplicatedStorage").unwrap();
        let story = {
            let state = engine.state.borrow();
            state.dom.at(storage).children.iter().copied().find(|&id| state.dom.at(id).name.to_string() == "Story").unwrap()
        };
        let container = crate::engine::story::story_container(&engine).unwrap();
        engine_lua::instance::set_parent(&engine, story, Some(container)).unwrap();
        run(&lua, &engine, r##"game:GetService("ContextActionService"):BindAction("Jump", function() end, true, Enum.KeyCode.Space)"##);
        let scene = crate::engine::story::build_scene(&engine, &[story], serde_json::Map::new());
        let layers_json = scene["layers"].as_array().unwrap();
        assert_eq!(layers_json.len(), layers, "{}", scene["layers"]);
        if touch {
            assert_eq!(layers_json[0]["playerGui"], Json::Bool(true), "a play run's story is in the PlayerGui");
            assert_eq!(layers_json[1]["playerGui"], Json::Bool(true));
            let names: Vec<&str> = scene["nodes"].as_array().unwrap().iter().filter_map(|n| n["name"].as_str()).collect();
            assert!(names.contains(&"ContextActionButton") && names.contains(&"ActionTitle"), "{names:?}");
        }
    }
}

// P6d: stacked objects under a finger and under the mouse, and fractional touch points (data/studio/stacked-input.json:
// the kit's case bodies and the client logs, replayed through the same prelude functions)

const STACKED_PRELUDE: &str = r##"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local GuiService = game:GetService("GuiService")
local RunService = game:GetService("RunService")
local player = Players.LocalPlayer
local PlayerGui = player:WaitForChild("PlayerGui")
local Log = {}
local function fmt(v)
	local k = typeof(v)
	if k == "Vector2" then
		return string.format("(%g,%g)", v.X, v.Y)
	elseif k == "number" then
		return string.format("%g", v)
	elseif k == "EnumItem" then
		return v.Name
	elseif k == "Instance" then
		return v:GetFullName()
	end
	return tostring(v)
end
local function log(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	local line = table.concat(parts, " ")
	for _, d in DROP do
		if string.find(line, d, 1, true) then
			return
		end
	end
	table.insert(Log, line)
end
local function frames(n)
	for _ = 1, n or 1 do
		StepDisplay(1 / 60)
		Flush()
	end
	UpdateAll()
end
local function finish()
	return Log
end
local VIM = {}
function VIM:SendTouchEvent(id, state, x, y)
	Dispatch({ type = if state == 0 then "down" elseif state == 2 then "up" else "move", x = x, y = y, button = 1, finger = id })
end
function VIM:SendMouseMoveEvent(x, y)
	Dispatch({ type = "move", x = x, y = y })
end
function VIM:SendMouseButtonEvent(x, y, button, down)
	Dispatch({ type = if down then "down" else "up", x = x, y = y, button = button + 1 })
end
function VIM:HandleGamepadConnect() end
function VIM:HandleGamepadButtonInput(_, code, value)
	Dispatch({ type = "key", key = code.Name, down = value == 1 })
end
function VIM:SendMouseWheelEvent(x, y, forward)
	Dispatch({ type = "wheel", x = x, y = y, notches = if forward then 1 else -1 })
end
function VIM:SendKeyEvent(down, code)
	Dispatch({ type = "key", key = code.Name, down = down })
end
-- (a client's hit lists exist from its first frame: input and GetGuiObjectsAtPosition meet the GUI as each frame drew it)
PlayerGui:GetGuiObjectsAtPosition(0, 0)
-- (the kit's prelude waits until UserInputService has seen an injected event, which a client takes a frame to deliver,
-- then two frames: three frames a step, which Activated's click count can tell apart from two)
local function touchAt(id, state, x, y)
	VIM:SendTouchEvent(id, state, x, y)
	frames(3)
end
local function mouseTo(x, y)
	VIM:SendMouseMoveEvent(x, y, game)
	frames(3)
end
local function mouseButton(down, x, y)
	VIM:SendMouseButtonEvent(x, y, 0, down, game, 0)
	frames(3)
end
local function waitInput(signal, kind, send)
	send()
	frames(3)
end
"##;

/// Runs case `name` of data/studio/stacked-input.json in a fresh 800 x 600 client of its device and compares its log with
/// the client's line by line: the first difference, with the lines around it, is the error.
fn stacked_case(name: &str) -> Result<(), String> {
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/stacked-input.json")).expect("stacked-input.json");
    stacked_case_of(&data, name)
}

fn stacked_case_of(data: &Json, name: &str) -> Result<(), String> {
    let case = &data[name];
    let device = (case["device"] == "touch").then_some(r_engine::client_profile::DeviceKind::Touch);
    let (lua, engine) = start_with(800.0, 600.0, "play", device);
    // `drop`: one substring (P6d) or several (P6e)
    let drops: Vec<String> = match &case["drop"] {
        Json::String(d) => vec![d.clone()],
        Json::Array(list) => list.iter().filter_map(|d| d.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    };
    let drop = format!("{{ {} }}", drops.iter().map(|d| format!("{d:?}")).collect::<Vec<_>>().join(", "));
    let source = format!("local DROP = {drop}\n{STACKED_PRELUDE}\nResult = (function()\n{}\nend)()\n", case["body"].as_str().expect("body"));
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    hooks(&lua, &engine, &env).expect("hooks");
    let function = lua.load(source).set_name("=Test").set_environment(env.clone()).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("{name}: script failed: {message}");
    }
    // `timing`: the click cases log the seconds since the last Activated, which follow the client's real time: cut them
    // (the client's lines were cut the same way)
    let timing = case["timing"] == true;
    let cut = |line: String| {
        if !timing {
            return line;
        }
        if let Some(at) = line.find(" +").filter(|&at| line[at..].contains(" s")) {
            return line[..at].to_string();
        }
        line.strip_suffix(" first").map_or(line.clone(), str::to_string)
    };
    let got: Vec<String> = env.raw_get::<LuaTable>("Result").expect("Result").sequence_values::<String>().map(|l| cut(l.unwrap())).collect();
    let mut client: Vec<String> = case["client"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
    // `docs`: the lines Roblox's reference answers otherwise, by their place in `client`: the reference holds
    for (line, text) in case["docs"].as_object().into_iter().flatten() {
        client[line.parse::<usize>().unwrap()] = text.as_str().unwrap().to_string();
    }
    let client: Vec<String> = client.into_iter().filter(|l| !drops.iter().any(|d| l.contains(d.as_str()))).collect();
    if let Ok(dir) = std::env::var("STACKED_INPUT_DUMP") {
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.txt")), got.join("\n"));
    }
    // `scenes`: the "== " scenes compared; the case runs whole, its other scenes measured but not followed (U05)
    let scenes = |log: Vec<String>| -> Vec<String> {
        let Some(list) = case["scenes"].as_array() else { return log };
        let wanted: Vec<&str> = list.iter().filter_map(Json::as_str).collect();
        let mut on = false;
        log.into_iter()
            .filter(|line| {
                if let Some(title) = line.strip_prefix("== ") {
                    on = wanted.contains(&title);
                }
                on
            })
            .collect()
    };
    let (got, client) = (scenes(got), scenes(client));
    if let Some(line) = (0..got.len().max(client.len())).find(|&i| got.get(i) != client.get(i)) {
        let from = line.saturating_sub(6);
        let context = |log: &[String]| log[from.min(log.len())..(line + 4).min(log.len())].join("\n");
        return Err(format!("{name}: line {} differs\n--- r-interface:\n{}\n--- client:\n{}", line + 1, context(&got), context(&client)));
    }
    Ok(())
}

/// Runs the cases and fails with each failing case's first difference
fn stacked_cases(names: &[&str]) {
    let failures: Vec<String> = names.iter().filter_map(|name| stacked_case(name).err()).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A finger over a top object T and a bottom object F (a Frame) or B (a TextButton), in one ScreenGui, F's in a lower
/// ScreenGui or T a child of F, for 15 kinds of T (Active or not: buttons, frames, labels, images, TextBoxes,
/// ScrollingFrames, a CanvasGroup, a non-interactable and a transparent Active frame): which of them get each event.
#[test]
fn stacked_touch_input_matches_a_client() {
    stacked_cases(&["stack2_same", "stack2_lower", "stack2_nested"]);
}

/// A finger across ScreenGuis: hover a lower ScreenGui keeps while an upper one sinks the touch, three ScreenGuis, two
/// Active objects in one, a label above the Active object, an Active ancestor, Active changed during a touch,
/// DisplayOrder, Global ZIndex and two fingers.
#[test]
fn touch_across_screen_guis_matches_a_client() {
    stacked_cases(&["stack3"]);
}

/// A ScrollingFrame over stacked objects keeps the touch from them until the finger passes the slop or the release; the
/// legacy Mouse, a TextBox's focus and UserInputService's touch signals with a button below.
#[test]
fn touch_on_scrolling_frames_and_text_boxes_matches_a_client() {
    stacked_cases(&["stack4"]);
}

/// Touches at fractional points: InputObject Position and Delta, GetMouseLocation and hit-testing keep the fractions, the
/// GuiObject events' arguments and the legacy Mouse floor them, a ScrollingFrame follows fractional steps.
#[test]
fn fractional_touch_points_match_a_client() {
    stacked_cases(&["frac"]);
}

/// The mouse over the same stacks: in one ScreenGui every object under the cursor is hovered (an Active object sinks
/// nothing), a ScreenGui with an Active object under the cursor keeps the movement and the buttons from lower ones.
#[test]
fn stacked_mouse_input_matches_a_client() {
    stacked_cases(&["mstack_same", "mstack_lower", "mstack_nested", "mstack2", "mscroll"]);
}

/// More stacks (P6e, IN14b), a finger and the mouse: a ScreenGui inside a GuiObject takes the input above the ScreenGui
/// holding it (P4d); a SurfaceGui and a BillboardGui in PlayerGui without an Adornee get nothing; a Draggable frame or a
/// UIDragDetector below an Active object (a finger: hover only, no drag; the mouse: the drag), the drag's move before the
/// move's events, a UIDragDetector drag keeping the movement from the objects under it; a TextBox below an Active object
/// or an inactive button; the mouse's second and third buttons over stacks and the legacy Mouse's buttons (only for what
/// the GUI did not process).
#[test]
fn more_stacks_match_a_client() {
    stacked_cases(&["stack5_touch", "stack5_mouse", "mbuttons", "mlegacy"]);
}

/// Objects with a UICorner, turned ones and negative sizes, and what meets an object by its rect instead (OT3): see
/// hit.rs. Each case ran in two sessions of a 0.747 client with identical logs.
#[test]
fn rounded_objects_take_the_mouse_as_a_client_does() {
    stacked_cases(&["round_mouse", "round2_mouse", "round3_mouse", "round4_mouse", "round5_mouse", "round6_mouse", "round7_mouse"]);
}

/// A left press a ScrollingFrame heard and holds (T1): where it keeps the movement (the cells of its rect, from its top to its
/// canvas's height below it, while it can scroll down), what it keeps it from (entered and left alone in its ScreenGui,
/// nothing below that), which frames do, several frames, what is above them, MouseMoved and gameProcessed; a frame whose
/// thumb was held once; a thumb dragged past the ends of its track; Draggable objects; random stacks.
#[test]
fn held_frames_keep_the_movement_as_a_client_does() {
    stacked_cases(&["held1", "held2", "held4", "held5", "held6", "held7", "held8", "held9", "held10"]);
}

/// The wheel over stacks (T1): ScreenGui by ScreenGui, what is below the frame that takes it joins silently and leaves so;
/// designed stacks and random ones.
#[test]
fn the_wheel_over_stacks_matches_a_client() {
    stacked_cases(&["wheel1", "wheel2", "wheel4", "wheel5"]);
}

/// A UIDragDetector's drag (T2): which objects the mouse meets as it moves and jumps (those of its cell before the object moved,
/// as they lie after), what they get, what the drag keeps from the other ScreenGuis, the release and what the press lay over; its
/// object as an Active one that is no button or TextBox; what is above and below it, the drag styles, what ends a drag; random
/// stacks.
#[test]
fn detector_drags_meet_the_mouse_as_in_a_client() {
    stacked_cases(&["jump1", "jump2", "jump3", "jumpr2"]);
}

/// Draggable objects under the mouse (T2): each in its turn, several under one press, not activated; a focused TextBox (asked
/// first, what is below it entered alone) and TextBoxes over buttons, the second button over them; random stacks.
#[test]
fn draggable_objects_and_text_boxes_meet_the_mouse_as_in_a_client() {
    stacked_cases(&["jump4", "jump5", "jump6", "jumpd2"]);
}

/// A finger's drags (T2): a UIDragDetector's and Draggable objects', by steps and jumps, and what is above and below them.
#[test]
fn drags_by_a_finger_meet_what_is_under_it_as_in_a_client() {
    stacked_cases(&["jump_touch", "jump6_touch"]);
}

/// What pointer input and GetGuiObjectsAtPosition meet in the frame of a change (U05): the GUI as the last frame drew it, taken after
/// the PreRender handlers (GetGuiObjectsAtPosition wholly but for Enabled, DisplayOrder and corners; input by places alone), a read
/// of an object's absolute place, two taps or clicks on a button made in the frame before (IN15b), the session's first touch.
#[test]
fn hits_meet_the_gui_as_the_frame_drew_it() {
    stacked_cases(&["u05_hitlist", "u05_hitlist2", "u05_taps_mouse", "u05_taps_touch", "u05_taps2_mouse", "u05_taps2_touch"]);
}

/// Objects moved to another ScreenGui, or whose ScreenGui is turned off, taken out, destroyed or moved, while the mouse or a finger
/// is over them or pressing them (U05): a client keeps what the pointer is over, and what a press reached, per ScreenGui.
#[test]
fn input_is_kept_per_screen_gui_as_in_a_client() {
    stacked_cases(&["u05_pergui_mouse", "u05_pergui_touch"]);
}

/// The second and third buttons during a UIDragDetector's drag, a dragged object's ancestor hidden, a TextBox with a detector, and a
/// finger's Press coming back (U05; the scenes r-interface follows, notes/interaction.md names the others).
#[test]
fn drags_and_presses_coming_back_match_a_client() {
    stacked_cases(&["u05_dragx_mouse", "u05_dragx_touch", "u05_touchkept_touch", "u05_touchkept2_touch"]);
}

/// Every case of the file STACKED_CASES names (stacked-input.json's form): for cases kept out of the repository
#[test]
#[ignore = "needs STACKED_CASES"]
fn stacked_cases_of_a_file() {
    let text = std::fs::read_to_string(std::env::var("STACKED_CASES").expect("STACKED_CASES")).expect("the file");
    let data: Json = serde_json::from_str(&text).expect("JSON");
    let names: Vec<&String> = data.as_object().unwrap().keys().filter(|name| !name.starts_with('_')).collect();
    let failures: Vec<String> = names.iter().filter_map(|name| stacked_case_of(&data, name).err()).collect();
    assert!(failures.is_empty(), "{}", failures.join("

"));
}

/// The D-pad over 84 random buttons without and with UICorners (UDim 1, 0), every button and direction (336 presses, two
/// sessions identical): the corners change four picks, where a button over another's centre no longer covers it.
#[test]
fn rounded_buttons_navigate_as_in_a_client() {
    stacked_cases(&["nav"]);
}

#[test]
fn rounded_objects_take_a_finger_as_a_client_does() {
    stacked_cases(&["round_touch", "round2_touch", "round3_touch", "round4_touch", "round5_touch"]);
}

/// Where GetGuiObjectsAtPosition lists an object in a 0.747 client (data/studio/hit-shapes.json, two sessions identical):
/// 124 objects scanned point by point: every class with a UICorner, radii by scale and offset, below zero and over half the
/// shorter side, per corner, under UIScales, turned (their own Rotation and a parent's), with strokes and borders, of negative
/// and zero size, ScrollingFrames cut to their unturned rects, children of rounded parents that clip (by their rects), and
/// fractions of a point (rounded, a half up).
#[test]
fn hit_shapes_match_a_client() {
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/hit-shapes.json")).expect("hit-shapes.json");
    for set in data["sets"].as_array().unwrap() {
        let (lua, engine) = start_with(1280.0, 720.0, "play", None);
        let cases = set["cases"].as_object().unwrap();
        let rows: String = cases.iter().map(|(name, case)| format!("[{name:?}] = {{ {}, {} }}, ", case["at"], case["rows"])).collect();
        let fractions: String = set["fractions"].as_array().into_iter().flatten().map(|row| format!("{row}, ")).collect();
        let build = set["build"].as_str().unwrap();
        let source = format!(
            "local DROP = {{}}\n{STACKED_PRELUDE}\n{build}\nlocal Rows = {{ {rows} }}\nlocal Fractions = {{ {fractions} }}\n{HIT_SHAPES}"
        );
        run(&lua, &engine, &source);
    }
}

/// Checks the objects of a set of data/studio/hit-shapes.json (`cases`) against the client's rows: their places and sizes, and
/// in every row the points around both ends of the client's run and its middle (or five across a row it has none in)
const HIT_SHAPES: &str = r##"
UpdateAll()
local Bad = {}
local function Listed(O, X, Y)
	for _, Hit in PlayerGui:GetGuiObjectsAtPosition(X, Y) do
		if Hit == O then
			return true
		end
	end
	return false
end
for _, C in cases do
	local Client = assert(Rows[C.name], C.name)
	local P, Z = C.target.AbsolutePosition, C.target.AbsoluteSize
	local At = string.format("%.9g,%.9g %.9g,%.9g", P.X - C.x, P.Y - C.y, Z.X, Z.Y)
	if At ~= Client[1] then
		table.insert(Bad, `{C.name} is at {At}, a client's at {Client[1]}`)
	end
	local ByRow = {}
	for Y, First, Last in string.gmatch(Client[2], "(%d+):(%d+)%-(%d+)") do
		ByRow[tonumber(Y)] = { tonumber(First), tonumber(Last) }
	end
	for Y = 0, C.h do
		local Row = ByRow[Y]
		local Points = if Row
			then { Row[1] - 1, Row[1], Row[1] + 1, (Row[1] + Row[2]) // 2, Row[2] - 1, Row[2], Row[2] + 1 }
			else { 0, C.w // 4, C.w // 2, C.w * 3 // 4, C.w }
		for _, X in Points do
			local Want = Row ~= nil and X >= Row[1] and X <= Row[2]
			if Listed(C.target, C.x + X, C.y + Y) ~= Want then
				table.insert(Bad, `{C.name} at {X}, {Y}: a client {if Want then "lists" else "does not list"} it`)
				break
			end
		end
	end
end
for _, Line in Fractions do
	local Round
	for _, C in cases do
		if C.name == "r_0.5_0" then
			Round = C
		end
	end
	local Y, First, Last, Count = string.match(Line, "(%S+) (%S+) (%S+) (%S+)")
	local Found = {}
	for I = 0, 200 do
		if Listed(Round.target, Round.x + I * 0.25, Round.y + tonumber(Y)) then
			table.insert(Found, I * 0.25)
		end
	end
	if Found[1] ~= tonumber(First) or Found[#Found] ~= tonumber(Last) or #Found ~= tonumber(Count) then
		table.insert(Bad, `fractions at y {Y}: {Found[1]} {Found[#Found]} {#Found}, a client's {First} {Last} {Count}`)
	end
end
assert(#Bad == 0, #Bad .. " differ: " .. table.concat(Bad, "; ", 1, math.min(#Bad, 40)))
"##;

/// Clicks where buttons of ScreenGuis of equal DisplayOrder overlap (P4d, LA-NESTED-SG): the click goes to the topmost of
/// GetGuiObjectsAtPosition's list, which orders ScreenGuis by when they came into the PlayerGui (a subtree's ScreenGuis
/// parents first), not by when they were made or last enabled, and not by the order they are drawn in (a ScreenGui enabled
/// again is drawn on top and still clicked under); a ScreenGui inside a frame of an invisible frame of a disabled
/// ScreenGui is clicked.
#[test]
fn clicks_over_screen_guis_follow_a_clients_order() {
    stacked_cases(&["nested_order_mouse"]);
}

// P4d: the order a client draws ScreenGuis in and meets them in with input (data/studio/screen-gui-order.json: the probe's
// scenes, run after this stand-in of its header, and the client's log and captures)

const ORDER_PRELUDE: &str = r##"
local Players = game:GetService("Players")
local GuiService = game:GetService("GuiService")
local PG = Players.LocalPlayer:WaitForChild("PlayerGui")
local Log = {}
local function L(...)
	local T = {}
	for I = 1, select("#", ...) do
		T[I] = tostring((select(I, ...)))
	end
	table.insert(Log, table.concat(T, " "))
end
local Inset = GuiService:GetGuiInset()
local Made = {}
local function SG(Name, Order, Parent)
	local G = Instance.new("ScreenGui")
	G.Name = Name
	G.DisplayOrder = Order or 0
	G.IgnoreGuiInset = true
	G.ResetOnSpawn = false
	G.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
	table.insert(Made, G)
	if Parent then
		G.Parent = Parent
	end
	return G
end
local function Box(Name, Parent, X, Y, Colour, W, H)
	local F = Instance.new("Frame")
	F.Name = Name
	F.Position = UDim2.fromOffset(X, Y)
	F.Size = UDim2.fromOffset(W or 300, H or 300)
	F.BackgroundColor3 = Colour
	F.BorderSizePixel = 0
	F.Parent = Parent
	return F
end
local RED, GREEN, BLUE, YELLOW = Color3.fromRGB(220, 40, 40), Color3.fromRGB(40, 200, 60), Color3.fromRGB(40, 90, 230), Color3.fromRGB(230, 210, 40)
local function Frames(N)
	for _ = 1, N or 3 do
		StepDisplay(1 / 60)
		Flush()
	end
	UpdateAll()
end
local function At(X, Y)
	local Names = {}
	for _, O in PG:GetGuiObjectsAtPosition(X, Y - Inset.Y) do
		table.insert(Names, O.Name)
	end
	return table.concat(Names, ",")
end
local function Cleanup()
	for _, G in Made do
		G:Destroy()
	end
	Made = {}
end
local BG = Instance.new("ScreenGui")
BG.Name = "P4dBackdrop"
BG.DisplayOrder = -100
BG.IgnoreGuiInset = true
BG.ResetOnSpawn = false
Box("Back", BG, 0, 0, Color3.fromRGB(20, 20, 26), 1600, 1000)
BG.Parent = PG
local Scenes = {}
local function Scene(Name, Build)
	table.insert(Scenes, { Name, Build })
end
"##;

const ORDER_LOOP: &str = r##"
for _, S in Scenes do
	local Name, Build = S[1], S[2]
	local Ok, Err = pcall(Build)
	if not Ok then
		L(Name, "error", Err)
	end
	Frames(4)
	L(Name, "at350", At(350, 350), "at250", At(250, 250), "at450", At(450, 450), "at150", At(150, 150), "at550", At(550, 550))
	for _, G in Made do
		if G:IsA("ScreenGui") then
			L("  ", G:GetFullName(), "abs", G.AbsolutePosition, G.AbsoluteSize, "enabled", G.Enabled, "order", G.DisplayOrder)
		end
	end
	Capture(Name)
	Cleanup()
	Frames(2)
end
BG:Destroy()
Result = Log
"##;

/// The colour of the topmost drawn node at (x, y) of a scene (the renderer's layer order: the PlayerGui pass, then
/// DisplayOrder, stable; draw lists in order), named as the probe names it.
fn top_colour(scene: &Json, x: f64, y: f64) -> String {
    let nodes: std::collections::HashMap<u64, &Json> =
        scene["nodes"].as_array().into_iter().flatten().filter_map(|node| Some((node["id"].as_u64()?, node))).collect();
    let mut layers: Vec<&Json> = scene["layers"].as_array().into_iter().flatten().collect();
    let core = |layer: &Json| layer["playerGui"] != Json::Bool(true);
    layers.sort_by(|a, b| core(a).cmp(&core(b)).then(a["displayOrder"].as_f64().unwrap_or(0.0).total_cmp(&b["displayOrder"].as_f64().unwrap_or(0.0))));
    fn visit(entry: &Json, nodes: &std::collections::HashMap<u64, &Json>, x: f64, y: f64, top: &mut Option<[f64; 3]>) {
        if let Some(list) = entry["draw"].as_array() {
            for item in list {
                visit(item, nodes, x, y, top);
            }
            return;
        }
        let Some(node) = entry.as_u64().and_then(|id| nodes.get(&id)) else { return };
        let rect: Vec<f64> = node["rect"].as_array().into_iter().flatten().filter_map(Json::as_f64).collect();
        let colour: Vec<f64> = node["bg"]["color"].as_array().into_iter().flatten().filter_map(Json::as_f64).collect();
        let shown = node["visible"] != Json::Bool(false) && node["bg"]["transparency"].as_f64().unwrap_or(0.0) < 1.0;
        if shown && rect.len() == 4 && colour.len() == 3 && x >= rect[0] && x < rect[0] + rect[2] && y >= rect[1] && y < rect[1] + rect[3] {
            *top = Some([colour[0], colour[1], colour[2]]);
        }
    }
    let mut top = None;
    for layer in layers {
        visit(layer, &nodes, x, y, &mut top);
    }
    let Some(colour) = top else { return "nothing".into() };
    let rgb = colour.map(|c| (c * 255.0).round() as i64);
    let names = [("R", [220, 40, 40]), ("N", [40, 200, 60]), ("B", [40, 90, 230]), ("Y", [230, 210, 40]), ("bg", [20, 20, 26])];
    names.iter().find(|(_, c)| *c == rgb).map_or(format!("{}/{}/{}", rgb[0], rgb[1], rgb[2]), |(name, _)| name.to_string())
}

/// ScreenGuis against a 0.747 client (P4d, LA-NESTED-SG; data/studio/screen-gui-order.json, 41 scenes): ties of
/// DisplayOrder draw in the order the ScreenGuis came into the PlayerGui or turned Enabled, a subtree's children first
/// (a ScreenGui inside a frame of another that came in with it draws under it, one parented in later above it; a move
/// inside the PlayerGui keeps the order), and GetGuiObjectsAtPosition meets them in the order they came in, parents first,
/// Enabled aside; a ScreenGui inside a GuiObject (a Folder, a Model, a frame of an invisible frame or of a disabled
/// ScreenGui, two levels deep) is a ScreenGui of its own, by its own DisplayOrder, over the whole screen, and reads the
/// screen's size also outside the PlayerGui. Compares the log line by line and the colour on top at five points.
#[test]
fn screen_guis_draw_and_take_input_in_a_clients_order() {
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/screen-gui-order.json")).expect("screen-gui-order.json");
    let mut failures = Vec::new();
    let mut scenes = 0;
    for probe in data["probes"].as_array().unwrap() {
        let name = probe["probe"].as_str().unwrap();
        let (lua, engine) = start_with(1600.0, 1000.0, "play", None);
        let script = {
            let mut state = engine.state.borrow_mut();
            let class = engine.reflection.class_id("ModuleScript").unwrap();
            crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
        };
        let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
        hooks(&lua, &engine, &env).expect("hooks");
        let tops: Rc<std::cell::RefCell<Vec<(String, String)>>> = Rc::default();
        {
            let (engine, tops) = (engine.clone(), tops.clone());
            let capture = lua
                .create_function(move |_, scene_name: String| {
                    crate::engine::layout::update_all(&engine);
                    let roots = crate::engine::layers::screen_layers(&engine, &[]);
                    let scene = crate::engine::story::build_scene(&engine, &roots, serde_json::Map::new());
                    let top = [350.0, 250.0, 450.0, 150.0, 550.0].iter().map(|&p| top_colour(&scene, p, p)).collect::<Vec<_>>().join(" ");
                    tops.borrow_mut().push((scene_name, top));
                    Ok(())
                })
                .expect("capture");
            env.raw_set("Capture", capture).expect("capture");
        }
        let source = format!("{ORDER_PRELUDE}\n{}\n{ORDER_LOOP}", probe["scenes"].as_str().unwrap());
        let function = lua.load(source).set_name("=Test").set_environment(env.clone()).into_function().expect("compile");
        let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
        if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
            panic!("{name}: script failed: {message}");
        }
        let got: Vec<String> = env.raw_get::<LuaTable>("Result").expect("Result").sequence_values::<String>().map(Result::unwrap).collect();
        let client: Vec<String> = probe["log"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
        for i in 0..got.len().max(client.len()) {
            if got.get(i) != client.get(i) {
                failures.push(format!("{name} log line {}: client {:?}, r-interface {:?}", i + 1, client.get(i), got.get(i)));
            }
        }
        for (scene, top) in tops.borrow().iter() {
            scenes += 1;
            let want = probe["draw"][scene.as_str()].as_str().unwrap_or("(no capture)");
            if want != top {
                failures.push(format!("{name} {scene} on top at 350 250 450 150 550: client {want}, r-interface {top}"));
            }
        }
    }
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
    assert_eq!(scenes, 41);
}

/// A touch device's own scroll bars (P6e, IN12e): none on a frame nothing touched or scrolled; at full strength at once
/// from a script's CanvasPosition write and while a finger holds the frame (a still one too); 1 s after the write or the
/// release they fade out linearly over 0.5 s (a 0.747 client: 1.0006 / 0.4982 s ... over 14 cases); a desktop exports no
/// strength.
#[test]
fn touch_scroll_bars_show_and_fade_like_a_client() {
    let (lua, engine) = touch_client(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local g = Instance.new("ScreenGui")
g.Name = "Bars"
g.IgnoreGuiInset = true
g.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
for i = 1, 3 do
	local S = Instance.new("ScrollingFrame")
	S.Name = "F" .. i
	S.Position = UDim2.fromOffset(10 + (i - 1) * 95, 60)
	S.Size = UDim2.fromOffset(85, 300)
	S.CanvasSize = UDim2.fromOffset(0, 3000)
	S.Parent = g
end
for _ = 1, 10 do
	StepDisplay(1 / 60)
	Flush()
end
UpdateAll()
"##,
    );
    let frame = |name: &str| {
        let state = engine.state.borrow();
        state.dom.descendants(engine.world().game).into_iter().find(|&id| state.dom.at(id).name.to_string() == name).unwrap()
    };
    let (f1, f2, f3) = (frame("F1"), frame("F2"), frame("F3"));
    let strengths = || {
        let input = super::get(&engine).unwrap();
        let now = engine.state.borrow().sched.now;
        [f1, f2, f3].map(|id| input.touches.bar_strength(id, now))
    };
    let step = |frames: usize| {
        run(&lua, &engine, &format!("for _ = 1, {frames} do StepDisplay(1 / 60) Flush() end UpdateAll()"));
    };
    assert_eq!(strengths(), [0.0, 0.0, 0.0], "frames just made show no bars");
    // F2 scrolled by a script, a still finger on F3
    run(
        &lua,
        &engine,
        r##"
local g = game:GetService("Players").LocalPlayer.PlayerGui.Bars
g.F2.CanvasPosition = Vector2.new(0, 500)
Dispatch({ type = "down", x = 242, y = 210, button = 1, finger = 1 })
"##,
    );
    assert_eq!(strengths(), [0.0, 1.0, 1.0]);
    step(54);
    assert_eq!(strengths(), [0.0, 1.0, 1.0], "0.9 s on");
    step(15);
    let [_, fading, held] = strengths();
    assert!((fading - 0.7).abs() < 1e-6, "1.15 s after the write: {fading}");
    assert_eq!(held, 1.0, "a held frame shows its bars");
    step(30);
    assert_eq!(strengths(), [0.0, 0.0, 1.0], "the write's bars are gone 1.65 s after it");
    step(120);
    assert_eq!(strengths()[2], 1.0, "still held after 3.65 s");
    run(&lua, &engine, r##"Dispatch({ type = "up", x = 242, y = 210, button = 1, finger = 1 })"##);
    step(59);
    assert_eq!(strengths()[2], 1.0, "0.98 s after the release");
    step(16);
    assert!((strengths()[2] - 0.5).abs() < 1e-6, "1.25 s after the release: {}", strengths()[2]);
    step(16);
    assert_eq!(strengths()[2], 0.0, "1.52 s after the release");
    // exported: a touch device's scroll nodes carry the strength, a desktop's none
    let scene = |engine: &Rc<Engine>| {
        let gui = {
            let state = engine.state.borrow();
            state.dom.descendants(engine.world().game).into_iter().find(|&id| state.dom.at(id).name.to_string() == "Bars").unwrap()
        };
        crate::engine::story::build_scene(engine, &[gui], serde_json::Map::new())
    };
    let touch = scene(&engine);
    let scrolls: Vec<&Json> = touch["nodes"].as_array().unwrap().iter().filter(|n| n["scroll"].is_object()).collect();
    assert_eq!(scrolls.len(), 3);
    assert!(scrolls.iter().all(|n| n["scroll"]["touch"].as_f64() == Some(0.0)), "{scrolls:?}");
    let (lua, desktop) = start(800.0, 600.0);
    run(
        &lua,
        &desktop,
        r##"
local g = Instance.new("ScreenGui")
g.Name = "Bars"
g.Parent = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
local S = Instance.new("ScrollingFrame")
S.Size = UDim2.fromOffset(85, 300)
S.CanvasSize = UDim2.fromOffset(0, 3000)
S.Parent = g
"##,
    );
    let plain = scene(&desktop);
    assert!(plain["nodes"].as_array().unwrap().iter().filter(|n| n["scroll"].is_object()).all(|n| n["scroll"].get("touch").is_none()));
}

/// Activated's click count (P6e, IN15), a finger and the mouse: per button, one more than the button's last activation
/// when it was less than 0.5 s before, else 0. A button just made starts at 0, as Roblox's reference says ("starting at 0 for
/// the first activation"): the recording has 1 there, and the file's `docs` lines stand in for it.
#[test]
fn activated_click_counts_match_a_client() {
    stacked_cases(&["clicks_touch", "clicks_mouse", "clicks2_touch", "clicks2_mouse"]);
}

/// Scroll bar thumbs as a sim client 0.747 grabs and drags them (parity backlog SC-TINYBAR-INPUT): a press grabs the
/// thumb where it is drawn (at least 2t + 1 long, a horizontal one no longer than its window, a vertical one longer than
/// its window at the window's start), a faded-out bar's too, and 10 px of movement scroll 10 x canvas / window. Each
/// expected CanvasPosition is the client's.
#[test]
fn scroll_bar_thumbs_grab_where_drawn_and_drag_by_canvas_over_window() {
    let (lua, engine) = start(1600.0, 1000.0);
    run(
        &lua,
        &engine,
        r#"
local Root = Instance.new("ScreenGui")
Root.IgnoreGuiInset = true
Root.Parent = game:GetService("CoreGui")
local X = 20
local function case(name, w, h, t, horizontal, start, offsets)
	local f = Instance.new("ScrollingFrame")
	f.Name = name
	f.Position = UDim2.fromOffset(X, 40)
	f.Size = UDim2.fromOffset(w, h)
	f.CanvasSize = if horizontal then UDim2.fromOffset(1000, 0) else UDim2.fromOffset(0, 1000)
	f.ScrollBarThickness = t
	f.BorderSizePixel = 0
	f.ScrollingDirection = if horizontal then Enum.ScrollingDirection.X else Enum.ScrollingDirection.Y
	f.Parent = Root
	X += w + 20
	local function place()
		f.CanvasPosition = if horizontal then Vector2.new(start, 0) else Vector2.new(0, start)
		UpdateAll()
	end
	for _, case in offsets do
		local offset, expected = case[1], case[2]
		place()
		local p, s = f.AbsolutePosition, f.AbsoluteSize
		local x, y
		if horizontal then
			x, y = p.X + offset, p.Y + s.Y - t / 2
		else
			x, y = p.X + s.X - t / 2, p.Y + offset
		end
		-- (one display frame after each event, as the client probe moved: a frame applies the waiting movement)
		Dispatch({ type = "move", x = x, y = y })
		StepDisplay(1 / 60)
		Dispatch({ type = "down", x = x, y = y, button = 1 })
		StepDisplay(1 / 60)
		if horizontal then
			Dispatch({ type = "move", x = x + 10, y = y })
		else
			Dispatch({ type = "move", x = x, y = y + 10 })
		end
		StepDisplay(1 / 60)
		local got = if horizontal then f.CanvasPosition.X else f.CanvasPosition.Y
		Dispatch({ type = "up", button = 1 })
		StepDisplay(1 / 60)
		assert(math.abs(got - expected) < 1e-3, string.format("%s at %g: %g, client %g", name, offset, got, expected))
	end
	f:Destroy()
end
case("normal", 100, 200, 12, false, 0, { { 3, 50 }, { 38, 50 }, { 41, 0 }, { 100, 0 } })
case("normal400", 100, 200, 12, false, 400, { { 79, 400 }, { 81, 450 }, { 119, 450 }, { 121, 400 } })
case("least40", 100, 200, 40, false, 0, { { 3, 50 }, { 41, 50 }, { 60, 50 }, { 80, 50 }, { 82, 0 } })
case("least40at400", 100, 200, 40, false, 400, { { 58, 400 }, { 61, 450 }, { 120, 450 }, { 138, 450 }, { 141, 400 } })
case("least50", 100, 300, 50, false, 0, { { 3, 33.3333333 } })
case("fadehalf", 30, 30, 12, false, 0, { { 3, 333.3333333 } })
case("fadeout", 20, 20, 12, false, 0, { { 1, 500 }, { 10, 500 }, { 18, 500 } })
case("fadeout500", 20, 20, 12, false, 500, { { 1, 980 }, { 10, 980 } })
case("long", 100, 20, 12, false, 0, { { 1, 500 }, { 10, 500 } })
case("long500", 100, 20, 12, false, 500, { { 10, 980 } })
case("long2", 100, 10, 6, false, 0, { { 3, 990 } })
case("hshort", 30, 100, 12, true, 0, { { 3, 333.3333333 }, { 20, 333.3333333 }, { 26, 0 }, { 29, 0 } })
case("hshort485", 30, 100, 12, true, 485, { { 1, 485 }, { 3, 818.3333333 }, { 20, 818.3333333 }, { 29, 485 } })
case("hnormal", 200, 100, 12, true, 0, { { 3, 50 } })
"#,
    );
}

/// Thumbstick pushes in a 0.747 client (VirtualInputManager:HandleGamepadAxisInput in a keyboard-and-mouse client with a
/// gamepad connected, r-interface D3's st_ev probe, two sessions identical): the selection's moves and the direction its signals
/// carry, UserInputService's InputChanged / InputEnded and gameProcessed, re-arming, overrides, groups and skipped
/// candidates. Every answer is the client's. (GuiState is left out: the client sets the new selection's Hover before its
/// SelectionChanged, for the D-pad as for the stick, and r-interface after; backlog IN3d.) D3's place loaded the default PlayerModule,
/// whose gamepad controls bind Thumbstick1 and sink it once a gamepad is connected (U-CAS-NAV-CANCEL's diag_empty, two sessions:
/// moveThumbstick, every push gameProcessed with nothing ever selected): the test binds it as they do.
#[test]
fn thumbstick_pushes_match_a_client() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local GuiService = game:GetService("GuiService")
local UIS = game:GetService("UserInputService")
local PlayerGui = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
game:GetService("ContextActionService"):BindAction("moveThumbstick", function()
	return Enum.ContextActionResult.Sink
end, false, Enum.KeyCode.Thumbstick1)
local Gui = Instance.new("ScreenGui")
Gui.IgnoreGuiInset = true
Gui.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
Gui.Parent = PlayerGui
local Log = {}
local function Fmt(V)
	return string.format("(%g,%g,%g)", V.X, V.Y, V.Z)
end
for _, S in { "InputBegan", "InputChanged", "InputEnded" } do
	UIS[S]:Connect(function(Io, Gp)
		if Io.UserInputType == Enum.UserInputType.MouseMovement then return end
		table.insert(Log, string.format("UIS.%s %s %s %s pos=%s d=%s gp=%s", S, Io.UserInputType.Name, Io.KeyCode.Name, Io.UserInputState.Name, Fmt(Io.Position), Fmt(Io.Delta), tostring(Gp)))
	end)
end
local function Btn(Name, X, Y, W, H, Parent, Props)
	local O = Instance.new("TextButton")
	O.Name = Name
	O.Position = UDim2.fromOffset(X, Y)
	O.Size = UDim2.fromOffset(W or 100, H or 40)
	for K, V in Props or {} do
		O[K] = V
	end
	O.Parent = Parent or Gui
	for _, S in { "SelectionGained", "SelectionLost" } do
		O[S]:Connect(function(Way) table.insert(Log, `{O.Name}.{S} {Way.Name}`) end)
	end
	O.SelectionChanged:Connect(function(Am, Prev, New)
		table.insert(Log, `{O.Name}.SelectionChanged {Am} {Prev and Prev.Name or "nil"} {New and New.Name or "nil"}`)
	end)
	return O
end
local function Clear()
	-- (as D3's st_ev clears: the buttons go, and the selected one with them; no script clears the selection)
	for _, Child in Gui:GetChildren() do
		Child:Destroy()
	end
	Flush()
	table.clear(Log)
end
local function Stick(X, Y, Which)
	Dispatch({ type = "stick", x = X, y = Y, stick = Which })
	TakeInput()
	Flush()
end
local function Sel()
	return GuiService.SelectedObject and GuiService.SelectedObject.Name or "nil"
end
local function Select(O)
	UpdateAll()
	GuiService.SelectedObject = O
	Flush()
	table.clear(Log)
end
local function Push(From, Degrees)
	Select(From)
	local R = math.rad(Degrees)
	Stick(math.cos(R), math.sin(R))
	local Picked = Sel()
	Stick(0, 0)
	return Picked
end
local function Check(Label, Answer, Client)
	assert(Answer == Client, `{Label}: {Answer}, client {Client}`)
end
local function Ring()
	Clear()
	local C = Btn("C", 350, 280)
	Btn("U", 350, 140) Btn("Dn", 350, 420) Btn("L", 150, 280) Btn("R", 550, 280)
	Btn("UR", 550, 140) Btn("DL", 150, 420) Btn("UL", 150, 140) Btn("DR", 550, 420)
	return C
end

-- the push's pick and the direction its signals carry, and the whole event order once
local C = Ring()
Select(C)
Stick(1, 0)
Stick(0, 0)
Check("events at 0", table.concat(Log, " | "), "C.SelectionLost Right | R.SelectionGained Right | C.SelectionChanged false C R | R.SelectionChanged true C R"
	.. " | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(1,0,0) d=(1,0,0) gp=true | UIS.InputEnded Gamepad1 Thumbstick1 End pos=(0,0,0) d=(-1,0,0) gp=true")
local Picks = {}
for _, Degrees in { 0, 30, 45, 60, 90, 135, 180, 200, 270, 315, 340 } do
	C = Ring()
	Select(C)
	local R = math.rad(Degrees)
	Stick(math.cos(R), math.sin(R))
	local Way = Log[1] and string.match(Log[1], "SelectionLost (%a+)") or "-"
	table.insert(Picks, `{Degrees}:{Sel()}/{Way}`)
	Stick(0, 0)
end
Check("picks", table.concat(Picks, " "), "0:R/Right 30:UR/Right 45:UR/Right 60:C/- 90:U/Up 135:UL/Left 180:L/Left 200:DL/Left 270:Dn/Down 315:DR/Right 340:DR/Right")

-- gameProcessed: Thumbstick1 always (moveThumbstick sinks what the navigation leaves), Thumbstick2 never; nothing selected,
-- navigation off, nowhere to go
C = Ring()
Select(nil)
Stick(1, 0)
Stick(0, 0)
Check("nothing selected", Sel() .. " | " .. table.concat(Log, " | "), "nil | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(1,0,0) d=(1,0,0) gp=true | UIS.InputEnded Gamepad1 Thumbstick1 End pos=(0,0,0) d=(-1,0,0) gp=true")
GuiService.GuiNavigationEnabled = false
Select(C)
Stick(1, 0)
Stick(0, 0)
Check("navigation off", Sel() .. " | " .. table.concat(Log, " | "), "C | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(1,0,0) d=(1,0,0) gp=true | UIS.InputEnded Gamepad1 Thumbstick1 End pos=(0,0,0) d=(-1,0,0) gp=true")
GuiService.GuiNavigationEnabled = true
Select(C)
Stick(1, 0, 2)
Stick(0, 0, 2)
Check("Thumbstick2", Sel() .. " | " .. table.concat(Log, " | "), "C | UIS.InputChanged Gamepad1 Thumbstick2 Change pos=(1,0,0) d=(1,0,0) gp=false | UIS.InputEnded Gamepad1 Thumbstick2 End pos=(0,0,0) d=(-1,0,0) gp=false")
Select(Gui.R)
Stick(1, 0)
Stick(0, 0)
Check("nowhere to go", Sel() .. " | " .. table.concat(Log, " | "), "R | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(1,0,0) d=(1,0,0) gp=true | UIS.InputEnded Gamepad1 Thumbstick1 End pos=(0,0,0) d=(-1,0,0) gp=true")

-- InputChanged for every change (none for the same position), InputEnded only at (0, 0)
Select(C)
for _, P in { { 0.2, 0 }, { 0.2, 0 }, { 0.3, 0.1 }, { 0.001, 0 }, { 0, 0.0001 }, { 0, 0 }, { 0, 0 } } do
	Stick(P[1], P[2])
end
Check("small moves", Sel() .. " | " .. table.concat(Log, " | "), "C | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(0.2,0,0) d=(0.2,0,0) gp=true"
	.. " | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(0.3,0.1,0) d=(0.1,0.1,0) gp=true | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(0.001,0,0) d=(-0.299,-0.1,0) gp=true"
	.. " | UIS.InputChanged Gamepad1 Thumbstick1 Change pos=(0,0.0001,0) d=(-0.001,0.0001,0) gp=true | UIS.InputEnded Gamepad1 Thumbstick1 End pos=(0,0,0) d=(0,-0.0001,0) gp=true")
-- a push arriving in two steps moves when it passes 0.6, along the angle it has then
Select(C)
Stick(0.5, 0.1)
local Before = Sel()
Stick(0.7, 0.75)
Check("ramp", Before .. ">" .. Sel() .. " " .. (string.match(table.concat(Log, " "), "SelectionLost (%a+)") or "-"), "C>UR Up")
Stick(0, 0)

-- re-arming: only once both axes are below 0.6 again
local Out = {}
for _, Path in {
	{ { 1, 0 }, { 0.3, 0.9 } },
	{ { 1, 0 }, { 0.59, 0.9 } },
	{ { 1, 0 }, { 0.61, 0.9 } },
	{ { 1, 0 }, { 0.3, 0.3 }, { 0.3, 0.9 } },
	{ { 0.7, 0.7 }, { 0.7, -0.7 } },
	{ { 0.7, 0.7 }, { 0.5, 0.5 }, { 0.7, -0.7 } },
	{ { 1, 0 }, { -1, 0 } },
	{ { 0.65, 0 }, { 0.65, 0.59 }, { 0.59, 0.65 } },
} do
	Select(C)
	local Trail = {}
	for _, P in Path do
		Stick(P[1], P[2])
		table.insert(Trail, Sel())
	end
	Stick(0, 0)
	table.insert(Out, table.concat(Trail, ">"))
end
Check("re-arm", table.concat(Out, " "), "R>R R>R R>R R>R>UR UR>UR UR>UR>UR R>R R>R>R")

-- NextSelection overrides by the push's side
Out = {}
for _, Degrees in { 0, 20, 40, 44, 46, 50, 70, 90, 135, 180, 225, 270, 300 } do
	Clear()
	C = Btn("C", 350, 280)
	local N = {}
	for I, Name in { "Up", "Down", "Left", "Right" } do
		N[Name] = Btn("N" .. Name, 20, 20 + 50 * I, 60, 30)
	end
	Btn("R", 550, 280) Btn("U", 350, 140) Btn("UR", 550, 140)
	C.NextSelectionUp, C.NextSelectionDown, C.NextSelectionLeft, C.NextSelectionRight = N.Up, N.Down, N.Left, N.Right
	table.insert(Out, `{Degrees}:{Push(C, Degrees)}`)
end
Check("overrides", table.concat(Out, " "), "0:NRight 20:NRight 40:NRight 44:NRight 46:NUp 50:NUp 70:NUp 90:NUp 135:NLeft 180:NLeft 225:NDown 270:NDown 300:NDown")
Out = {}
for _, Degrees in { 0, 30, 44, 46, 60 } do
	Clear()
	C = Btn("C", 350, 280)
	local NR = Btn("NR", 20, 20, 60, 30)
	Btn("R", 550, 280) Btn("U", 350, 140) Btn("UR", 550, 140)
	C.NextSelectionRight = NR
	table.insert(Out, `{Degrees}:{Push(C, Degrees)}`)
end
Check("override right only", table.concat(Out, " "), "0:NR 30:NR 44:NR 46:UR 60:C")

-- a SelectionGroup is searched first, its SelectionBehavior by the push's side
Out = {}
for _, Behavior in { Enum.SelectionBehavior.Escape, Enum.SelectionBehavior.Stop } do
	Clear()
	local G = Instance.new("Frame")
	G.Name = "G"
	G.Size = UDim2.fromOffset(800, 600)
	G.BackgroundTransparency = 1
	G.SelectionGroup = true
	G.SelectionBehaviorRight = Behavior
	G.SelectionBehaviorUp = Behavior
	G.Parent = Gui
	C = Btn("C", 350, 280, 100, 40, G)
	Btn("GFar", 700, 300, 60, 30, G)
	Btn("Near", 480, 280, 40, 40)
	Btn("OutUp", 350, 100, 100, 40)
	for _, Degrees in { 0, 90 } do
		table.insert(Out, `{Behavior.Name} {Degrees}:{Push(C, Degrees)}`)
	end
end
Check("group", table.concat(Out, " "), "Escape 0:GFar Escape 90:OutUp Stop 0:GFar Stop 90:C")

-- a candidate under a button drawn above it, and one outside a clipping Frame, are skipped
Clear()
C = Btn("C", 350, 280)
Btn("T", 550, 280)
Btn("Cover", 590, 290, 30, 20, nil, { ZIndex = 5, Selectable = false, Text = "" })
Btn("T2", 700, 280)
local Covered = Push(C, 0)
Clear()
C = Btn("C", 350, 280)
local Clip = Instance.new("Frame")
Clip.Position = UDim2.fromOffset(500, 250)
Clip.Size = UDim2.fromOffset(100, 100)
Clip.ClipsDescendants = true
Clip.BackgroundTransparency = 1
Clip.Parent = Gui
Btn("Hidden", 120, 30, 100, 40, Clip)
Btn("T2", 700, 300)
Check("eligibility", Covered .. " " .. Push(C, 0), "T2 T2")
"##,
    );
}

/// Interactable's flips fire Changed "GuiState" once on each object whose GuiState they move, before Interactable's own: the
/// core's (r-engine styles/mod.rs before_changed), not again from the input state this layer stores. Measured in a 0.747 client
/// (r-engine tools/parity/probes/style_reach.luau, expected/style_reach.txt): "2 2 2 Top.GuiState,Child.GuiState,Deep.GuiState,
/// Top.Interactable,Top.GuiState,Child.GuiState,Deep.GuiState,Top.Interactable", and "2 0 0" once the child is not Interactable
/// itself.
#[test]
fn interactable_flips_fire_one_gui_state_change_per_object() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r##"
local Gui = Instance.new("ScreenGui")
Gui.Parent = game:GetService("CoreGui")
local Top = Instance.new("Frame")
Top.Name = "Top"
Top.Size = UDim2.fromOffset(200, 200)
Top.Parent = Gui
local Child = Instance.new("TextButton")
Child.Name = "Child"
Child.Size = UDim2.fromOffset(100, 100)
Child.Parent = Top
local Deep = Instance.new("TextLabel")
Deep.Name = "Deep"
Deep.Parent = Child
UpdateAll()
-- the mouse over all three: their input state is Hover, which GuiState hides while they get no input
Dispatch({ type = "move", x = 50, y = 50 })
Flush()
local Counts, Order = {}, {}
for _, O in { Top, Child, Deep } do
	Counts[O] = 0
	O:GetPropertyChangedSignal("GuiState"):Connect(function() Counts[O] += 1 end)
	O.Changed:Connect(function(Name)
		if Name == "GuiState" or Name == "Interactable" then
			table.insert(Order, O.Name .. "." .. Name)
		end
	end)
end
local function Flip(Label)
	table.clear(Order)
	for O in Counts do
		Counts[O] = 0
	end
	Top.Interactable = false
	local Off = Top.GuiState.Name .. "," .. Child.GuiState.Name .. "," .. Deep.GuiState.Name
	Flush()
	Top.Interactable = true
	Flush()
	return `{Label} {Counts[Top]} {Counts[Child]} {Counts[Deep]} {table.concat(Order, ",")} off:{Off}`
end
local Got = { Flip("both") }
Child.Interactable = false
Flush()
table.insert(Got, Flip("child off"))
local Expected = {
	"both 2 2 2 Top.GuiState,Child.GuiState,Deep.GuiState,Top.Interactable,Top.GuiState,Child.GuiState,Deep.GuiState,Top.Interactable off:NonInteractable,NonInteractable,NonInteractable",
	"child off 2 0 0 Top.GuiState,Top.Interactable,Top.GuiState,Top.Interactable off:NonInteractable,NonInteractable,NonInteractable",
}
assert(table.concat(Got, "\n") == table.concat(Expected, "\n"), table.concat(Got, "\n"))
"##,
    );
}

/// The ST0 input cases' helpers (the styling captures' input prelude) on r-interface's input: `move`, `button` and `touch` send
/// their events in the next frame, after its Heartbeat count, as a client's VirtualInputManager events arrive; `frames` waits
/// for Heartbeats as the captures' prelude does, while [`run_stepping`] steps the display (each frame runs the engine's style
/// passes). A case starts between two frames. The expected logs are Roblox client captures of the same jobs in sessions whose
/// job resumes from Heartbeat:Wait inside the Heartbeat, as a game script does (the probe kit's recapture, two rounds that
/// agree line for line; each session's first job, wait_shape, logs `f2 HB` before `f3 changed1`): what a job writes after
/// `frames` fires its events after the Heartbeat's counting handler, at the next count, as r-engine runs them (r-engine's
/// signal_wait_flush probe)
const STYLE_INPUT_PRELUDE: &str = r##"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local GuiService = game:GetService("GuiService")
local RunService = game:GetService("RunService")
local player = Players.LocalPlayer
local PlayerGui = player:WaitForChild("PlayerGui")
local Frame = 0
local Conns = {}
local Guis = {}
local Log = {}
-- (input arrives in the frame it is sent in, after its Heartbeat count, as the client's VirtualInputManager events did)
local Pending = {}
table.insert(Conns, RunService.Heartbeat:Connect(function()
	Frame += 1
	local Events = Pending
	Pending = {}
	for _, Event in Events do
		Dispatch(Event)
	end
end))
local function fmt(v)
	local k = typeof(v)
	if k == "number" then
		return string.format("%g", v)
	elseif k == "EnumItem" then
		return v.Name
	elseif k == "Instance" then
		return v.Name
	end
	return tostring(v)
end
local function log(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	table.insert(Log, "f" .. Frame .. " " .. table.concat(parts, " "))
end
local function frames(n)
	for _ = 1, n or 1 do
		RunService.Heartbeat:Wait()
	end
end
local function connect(signal, fn)
	table.insert(Conns, signal:Connect(fn))
end
local function screen(name, props)
	local g = Instance.new("ScreenGui")
	g.Name = name or "Probe"
	g.IgnoreGuiInset = true
	g.ScreenInsets = Enum.ScreenInsets.None
	g.ResetOnSpawn = false
	g.ZIndexBehavior = Enum.ZIndexBehavior.Sibling
	for k, v in props or {} do
		g[k] = v
	end
	g.Parent = PlayerGui
	table.insert(Guis, g)
	return g
end
local function make(class, parent, props)
	local o = Instance.new(class)
	for k, v in props or {} do
		o[k] = v
	end
	o.Parent = parent
	return o
end
local Mouse = Vector2.zero
local function move(x, y)
	Mouse = Vector2.new(x, y)
	table.insert(Pending, { type = "move", x = x, y = y })
end
local function button(down)
	table.insert(Pending, { type = if down then "down" else "up", x = Mouse.X, y = Mouse.Y, button = 1 })
end
local function touch(id, st, x, y)
	table.insert(Pending, { type = if st == 0 then "down" elseif st == 1 then "move" else "up", x = x, y = y, button = 1 })
end
local function finish()
	for _, c in Conns do
		c:Disconnect()
	end
	for _, g in Guis do
		g:Destroy()
	end
	return Log
end
"##;

/// Runs `source` with the test hooks as a client runs a job: the display steps at 60 Hz while the script waits (at most 4,000
/// frames); panics with the script's error, else returns what it returns, as text
fn run_stepping(lua: &Lua, engine: &Rc<Engine>, source: &str) -> String {
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(lua, engine, script).expect("environment");
    hooks(lua, engine, &env).expect("hooks");
    let function = lua.load(source).set_name("=Test").set_environment(env).into_function().expect("compile");
    let call = engine_lua::globals::call(lua, engine, function, LuaMultiValue::new()).expect("call");
    for _ in 0..4000 {
        match call.outcome().unwrap() {
            CallOutcome::Finished(values) => return values.into_iter().next().and_then(|value| value.as_string().map(|text| text.to_string_lossy())).unwrap_or_default(),
            CallOutcome::Failed(message, _) => panic!("test script failed: {message}"),
            CallOutcome::Pending => {
                scheduler::step_display_duration(lua, engine, 1.0 / 60.0).expect("step");
            }
        }
    }
    panic!("test script did not finish")
}

/// GuiState and :Hover / :Press / :NonInteractable / :Idle state styles under the mouse, as a 0.747 client runs them (ST0's
/// st_states case with injected mouse input, captured in two Roblox sessions that agree): every object under the
/// cursor is Hover, a press makes the hovered objects without a hovered descendant Press, leaving while held is Idle and
/// coming back Press, a TextBox, an Active frame and a label take states as buttons do, Interactable false is
/// NonInteractable under the cursor, a hidden object is Idle; the state styles apply in the frame the input arrives, and the
/// session's first selection holds and shows Hover (f41-f43: R100-NAV's two sessions with the client's `--viewport`; the
/// first captures, without one, dropped it).
#[test]
fn style_states_states_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let case = r##"
-- ST0 states: GuiState and :Hover / :Press / :NonInteractable / :Idle styles under injected mouse input
local g = screen("ST")
local Sheet = Instance.new("StyleSheet")
Sheet.Parent = g
local Link = Instance.new("StyleLink")
Link.StyleSheet = Sheet
Link.Parent = g
local function rule(sel, props)
	local r = Instance.new("StyleRule")
	r.Selector = sel
	r:SetProperties(props)
	r.Parent = Sheet
	return r
end
rule(":Idle", { BorderSizePixel = 3 })
rule(":Hover", { BackgroundTransparency = 0.25 })
rule(":Press", { BackgroundTransparency = 0.5 })
rule(":NonInteractable", { BackgroundTransparency = 0.75 })
rule("Frame:Hover > TextButton", { TextTransparency = 0.5 })
local B = make("TextButton", g, { Name = "B", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 50), Text = "B" })
local Fr = make("Frame", g, { Name = "Fr", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 50) })
local C = make("TextButton", Fr, { Name = "C", Position = UDim2.fromOffset(10, 10), Size = UDim2.fromOffset(40, 30), Text = "C" })
local FA = make("Frame", g, { Name = "FA", Position = UDim2.fromOffset(500, 100), Size = UDim2.fromOffset(100, 50), Active = true })
local IB = make("ImageButton", g, { Name = "IB", Position = UDim2.fromOffset(100, 300), Size = UDim2.fromOffset(100, 50), Interactable = false })
local TL = make("TextLabel", g, { Name = "TL", Position = UDim2.fromOffset(300, 300), Size = UDim2.fromOffset(100, 50) })
local TB = make("TextBox", g, { Name = "TB", Position = UDim2.fromOffset(500, 300), Size = UDim2.fromOffset(100, 50), Text = "" })
local Objects = { B, Fr, C, FA, IB, TL, TB }
for _, o in Objects do
	connect(o.Changed, function(p)
		if p == "GuiState" then
			log(o.Name .. ".GuiState=" .. o.GuiState.Name)
		end
	end)
	connect(o.StyledPropertiesChanged, function()
		log(o.Name .. ".Styled bt=" .. string.format("%g", o:GetStyled("BackgroundTransparency")))
	end)
	connect(o.MouseEnter, function() log(o.Name .. ".MouseEnter") end)
	connect(o.MouseLeave, function() log(o.Name .. ".MouseLeave") end)
end
local function state(label)
	local parts = {}
	for _, o in Objects do
		table.insert(parts, string.format("%s=%s/bt%g/b%d", o.Name, o.GuiState.Name, o:GetStyled("BackgroundTransparency"), o:GetStyled("BorderSizePixel")))
	end
	log("STATE " .. label .. " " .. table.concat(parts, " ") .. " Ctt=" .. string.format("%g", C:GetStyled("TextTransparency")))
end
move(10, 10)
frames(3)
state("start")
move(150, 125)
frames(1)
state("on B +1")
frames(1)
state("on B +2")
button(true)
frames(1)
state("B down +1")
frames(1)
state("B down +2")
move(10, 10)
frames(2)
state("held out")
move(150, 125)
frames(2)
state("held back in")
button(false)
frames(2)
state("B up")
move(330, 125)
frames(2)
state("on C (in Fr)")
button(true)
frames(2)
state("C down")
button(false)
frames(2)
state("C up")
move(380, 140)
frames(2)
state("on Fr only")
move(550, 125)
frames(2)
state("on FA (Active frame)")
button(true)
frames(2)
state("FA down")
button(false)
move(350, 325)
frames(2)
state("on TL")
button(true)
frames(2)
state("TL down")
button(false)
move(150, 325)
frames(2)
state("on IB (not interactable)")
button(true)
frames(2)
state("IB down")
button(false)
move(550, 325)
frames(2)
state("on TB")
button(true)
frames(2)
state("TB down")
button(false)
frames(2)
state("TB up (focused " .. tostring(TB:IsFocused()) .. ")")
move(10, 10)
frames(2)
state("away")
TB:ReleaseFocus()
GuiService.SelectedObject = B
frames(2)
state("B selected")
GuiService.SelectedObject = nil
frames(2)
state("unselected")
B.Interactable = false
frames(2)
state("B not interactable")
B.Interactable = true
move(150, 125)
frames(2)
state("B interactable, hovered")
B.Visible = false
frames(2)
state("B hidden while hovered")
B.Visible = true
frames(2)
state("B shown again")
B.Active = false
frames(2)
state("B Active false")
B.Active = true
move(10, 10)
frames(2)
return table.concat(finish(), "\n")
"##;
    let client = r##"f1 B.Styled bt=0
f1 Fr.Styled bt=0
f1 C.Styled bt=0
f1 FA.Styled bt=0
f1 IB.Styled bt=0.75
f1 TL.Styled bt=0
f1 TB.Styled bt=0
f2 STATE start B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f3 B.MouseEnter
f3 B.GuiState=Hover
f3 B.Styled bt=0.25
f3 STATE on B +1 B=Hover/bt0.25/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f4 STATE on B +2 B=Hover/bt0.25/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f5 B.GuiState=Press
f5 B.Styled bt=0.5
f5 STATE B down +1 B=Press/bt0.5/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f6 STATE B down +2 B=Press/bt0.5/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f7 B.MouseLeave
f7 B.GuiState=Idle
f7 B.Styled bt=0
f8 STATE held out B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f9 B.MouseEnter
f9 B.GuiState=Press
f9 B.Styled bt=0.5
f10 STATE held back in B=Press/bt0.5/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f11 B.GuiState=Hover
f11 B.Styled bt=0.25
f12 STATE B up B=Hover/bt0.25/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f13 B.MouseLeave
f13 B.GuiState=Idle
f13 C.MouseEnter
f13 C.GuiState=Hover
f13 Fr.MouseEnter
f13 Fr.GuiState=Hover
f13 B.Styled bt=0
f13 Fr.Styled bt=0.25
f13 C.Styled bt=0.25
f14 STATE on C (in Fr) B=Idle/bt0/b3 Fr=Hover/bt0.25/b1 C=Hover/bt0.25/b1 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0.5
f15 C.GuiState=Press
f15 C.Styled bt=0.5
f16 STATE C down B=Idle/bt0/b3 Fr=Hover/bt0.25/b1 C=Press/bt0.5/b1 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0.5
f17 C.GuiState=Hover
f17 C.Styled bt=0.25
f18 STATE C up B=Idle/bt0/b3 Fr=Hover/bt0.25/b1 C=Hover/bt0.25/b1 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0.5
f19 C.MouseLeave
f19 C.GuiState=Idle
f19 C.Styled bt=0
f20 STATE on Fr only B=Idle/bt0/b3 Fr=Hover/bt0.25/b1 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0.5
f21 Fr.MouseLeave
f21 Fr.GuiState=Idle
f21 FA.MouseEnter
f21 FA.GuiState=Hover
f21 Fr.Styled bt=0
f21 C.Styled bt=0
f21 FA.Styled bt=0.25
f22 STATE on FA (Active frame) B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Hover/bt0.25/b1 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f23 FA.GuiState=Press
f23 FA.Styled bt=0.5
f24 STATE FA down B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Press/bt0.5/b1 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f25 FA.GuiState=Hover
f25 FA.MouseLeave
f25 FA.GuiState=Idle
f25 TL.MouseEnter
f25 TL.GuiState=Hover
f25 FA.Styled bt=0
f25 TL.Styled bt=0.25
f26 STATE on TL B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Hover/bt0.25/b1 TB=Idle/bt0/b3 Ctt=0
f27 TL.GuiState=Press
f27 TL.Styled bt=0.5
f28 STATE TL down B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Press/bt0.5/b1 TB=Idle/bt0/b3 Ctt=0
f29 TL.GuiState=Hover
f29 TL.MouseLeave
f29 TL.GuiState=Idle
f29 TL.Styled bt=0
f30 STATE on IB (not interactable) B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f32 STATE IB down B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f33 TB.MouseEnter
f33 TB.GuiState=Hover
f33 TB.Styled bt=0.25
f34 STATE on TB B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Hover/bt0.25/b1 Ctt=0
f35 TB.GuiState=Press
f35 TB.Styled bt=0.5
f36 STATE TB down B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Press/bt0.5/b1 Ctt=0
f37 TB.GuiState=Hover
f37 TB.Styled bt=0.25
f38 STATE TB up (focused true) B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Hover/bt0.25/b1 Ctt=0
f39 TB.MouseLeave
f39 TB.GuiState=Idle
f39 TB.Styled bt=0
f40 STATE away B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f41 B.GuiState=Hover
f41 B.Styled bt=0.25
f42 STATE B selected B=Hover/bt0.25/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f43 B.GuiState=Idle
f43 B.Styled bt=0
f44 STATE unselected B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f45 B.GuiState=NonInteractable
f45 B.Styled bt=0.75
f46 STATE B not interactable B=NonInteractable/bt0.75/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f47 B.GuiState=Idle
f47 B.MouseEnter
f47 B.GuiState=Hover
f47 B.Styled bt=0.25
f48 STATE B interactable, hovered B=Hover/bt0.25/b1 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f49 B.GuiState=Idle
f49 B.Styled bt=0
f50 STATE B hidden while hovered B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f52 STATE B shown again B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f54 STATE B Active false B=Idle/bt0/b3 Fr=Idle/bt0/b3 C=Idle/bt0/b3 FA=Idle/bt0/b3 IB=NonInteractable/bt0.75/b1 TL=Idle/bt0/b3 TB=Idle/bt0/b3 Ctt=0
f55 B.MouseLeave"##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), client);
}


/// A rule's Interactable false, as a 0.747 client takes it (r-engine's st4_interact case, two Roblox sessions with native mouse
/// input that agree): the button and its child are NonInteractable with the :NonInteractable style, the mouse neither hovers
/// nor presses them (GetGuiObjectsAtPosition still lists the button), and with the rule gone both are Idle under the cursor
/// until the mouse comes back
#[test]
fn style_states_styled_interactable_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let case = r##"
-- ST4b styled Interactable: a rule gives a button Interactable = false (its own value stays true). Its GuiState and state
-- styles, its hover and press events, and whether GetGuiObjectsAtPosition and a click reach it; then the rule goes.
local g = screen("ST4I")
local Sheet = Instance.new("StyleSheet")
Sheet.Parent = g
local Link = Instance.new("StyleLink")
Link.StyleSheet = Sheet
Link.Parent = g
local function rule(sel, props)
	local r = Instance.new("StyleRule")
	r.Selector = sel
	r:SetProperties(props)
	r.Parent = Sheet
	return r
end
rule(":Hover", { BackgroundTransparency = 0.25 })
rule(":Press", { BackgroundTransparency = 0.5 })
rule(":NonInteractable", { BackgroundTransparency = 0.75 })
local Off = rule("#S", { Interactable = false })
local S = make("TextButton", g, { Name = "S", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 50), Text = "S" })
local Kid = make("TextButton", S, { Name = "Kid", Position = UDim2.fromOffset(10, 10), Size = UDim2.fromOffset(30, 30), Text = "" })
for _, o in { S, Kid } do
	connect(o.Changed, function(p)
		if p == "GuiState" or p == "Interactable" then
			log(o.Name .. "." .. p .. "=" .. tostring(o[p]))
		end
	end)
	for _, s in { "MouseEnter", "MouseLeave", "InputBegan", "MouseButton1Down", "MouseButton1Click", "Activated" } do
		connect(o[s], function() log(o.Name .. "." .. s) end)
	end
end
local function state(label)
	local At = {}
	for _, o in PlayerGui:GetGuiObjectsAtPosition(150, 125) do
		table.insert(At, o.Name)
	end
	log("STATE " .. label, "S", S.Interactable, tostring(S:GetStyled("Interactable")), S.GuiState.Name, string.format("%g", S:GetStyled("BackgroundTransparency")),
		"Kid", Kid.GuiState.Name, "at", table.concat(At, ","))
end
move(10, 10)
frames(3)
state("start")
move(150, 125)
frames(3)
state("hovered")
button(true)
frames(3)
state("down")
button(false)
frames(3)
state("up")
Off.Parent = nil
frames(3)
state("rule gone")
move(10, 10)
frames(2)
move(150, 125)
frames(3)
state("hovered again")
move(10, 10)
frames(2)
return table.concat(finish(), "\n")
"##;
    let client = r##"f1 S.GuiState=Enum.GuiState.NonInteractable
f1 Kid.GuiState=Enum.GuiState.NonInteractable
f2 STATE start S true false NonInteractable 0.75 Kid NonInteractable at S
f5 STATE hovered S true false NonInteractable 0.75 Kid NonInteractable at S
f8 STATE down S true false NonInteractable 0.75 Kid NonInteractable at S
f11 STATE up S true false NonInteractable 0.75 Kid NonInteractable at S
f12 S.GuiState=Enum.GuiState.Idle
f12 Kid.GuiState=Enum.GuiState.Idle
f14 STATE rule gone S true true Idle 0 Kid Idle at S
f17 S.MouseEnter
f17 S.InputBegan
f17 S.GuiState=Enum.GuiState.Hover
f19 STATE hovered again S true true Hover 0.25 Kid Idle at S
f20 S.MouseLeave
f20 S.GuiState=Enum.GuiState.Idle"##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), client);
}

/// A keyboard-and-mouse client's selections (r-engine's st4_select2 case, Roblox sessions with native mouse input and the
/// client's `--viewport`, R100-NAV): every one holds and shows Hover, the session's first one 20 frames after a move too, a
/// frame or ten after a move, hovered or not. (ST4b's captures, where the first did not hold, came from headless clients
/// without a viewport, whose 1 x 1 camera drops it.)
#[test]
fn style_states_selection_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let case = r##"
-- ST4b selection 2: which keyboard-and-mouse selections the client drops (SelectionGained then SelectionLost at once):
-- the first one of a session long after the last mouse move, one a frame after a move, one ten frames after a move
local RunService = game:GetService("RunService")
local g = screen("ST4S2")
local B = make("TextButton", g, { Name = "B", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 50), Text = "B" })
local C = make("TextButton", g, { Name = "C", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 50), Text = "C" })
for _, o in { B, C } do
	connect(o.Changed, function(p)
		if p == "GuiState" then
			log(o.Name .. ".GuiState=" .. o.GuiState.Name)
		end
	end)
	connect(o.SelectionGained, function() log(o.Name .. ".SelectionGained") end)
	connect(o.SelectionLost, function() log(o.Name .. ".SelectionLost") end)
end
local function state(label)
	local Selected = GuiService.SelectedObject
	log("STATE " .. label, B.GuiState.Name, C.GuiState.Name, Selected and Selected.Name or "nil", UIS:GetLastInputType().Name,
		tostring(GuiService.GuiNavigationEnabled), tostring(GuiService.AutoSelectGuiEnabled), tostring(UIS.KeyboardEnabled), tostring(UIS.MouseEnabled))
end
move(10, 10)
frames(20)
log("-- the session's first selection, 20 frames after the last move")
GuiService.SelectedObject = B
frames(3)
state("B")
GuiService.SelectedObject = nil
frames(3)
log("-- a move, then a selection the next frame")
move(20, 20)
frames(1)
GuiService.SelectedObject = C
frames(3)
state("C a frame after a move")
GuiService.SelectedObject = nil
frames(3)
log("-- a move, then a selection ten frames after")
move(30, 30)
frames(10)
GuiService.SelectedObject = B
frames(3)
state("B ten frames after a move")
GuiService.SelectedObject = nil
frames(3)
log("-- the mouse over C, then C selected")
move(350, 125)
frames(3)
GuiService.SelectedObject = C
frames(3)
state("C hovered and selected")
GuiService.SelectedObject = nil
frames(3)
move(10, 10)
frames(2)
return table.concat(finish(), "\n")
"##;
    let client = r##"f19 -- the session's first selection, 20 frames after the last move
f20 B.SelectionGained
f20 B.GuiState=Hover
f22 STATE B Hover Idle B MouseMovement true true true true
f23 B.SelectionLost
f23 B.GuiState=Idle
f25 -- a move, then a selection the next frame
f27 C.SelectionGained
f27 C.GuiState=Hover
f29 STATE C a frame after a move Idle Hover C MouseMovement true true true true
f30 C.SelectionLost
f30 C.GuiState=Idle
f32 -- a move, then a selection ten frames after
f43 B.SelectionGained
f43 B.GuiState=Hover
f45 STATE B ten frames after a move Hover Idle B MouseMovement true true true true
f46 B.SelectionLost
f46 B.GuiState=Idle
f48 -- the mouse over C, then C selected
f49 C.GuiState=Hover
f52 C.SelectionGained
f54 STATE C hovered and selected Idle Hover C MouseMovement true true true true
f55 C.SelectionLost
f55 C.GuiState=Idle"##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), client);
}

/// A session's first selection holds like the next (r-engine's st4_select3 case run twice in one session): with the client's
/// `--viewport` both runs' selections hold and show Hover (R100-NAV's F3 and st4b sel3 sessions). ST4b's first run did not
/// hold because its headless client had no viewport (a 1 x 1 camera: F1, F4).
#[test]
fn style_states_first_selection_holds_like_the_next() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let case = r##"
-- ST4b selection 3: a job that selects one button of its own ScreenGui; run twice in one session (is the drop per session?)
local g = screen("ST4S3")
local X = make("TextButton", g, { Name = "X", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 50), Text = "X" })
connect(X.Changed, function(p)
	if p == "GuiState" then
		log("X.GuiState=" .. X.GuiState.Name)
	end
end)
connect(X.SelectionGained, function() log("X.SelectionGained") end)
connect(X.SelectionLost, function() log("X.SelectionLost") end)
move(10, 10)
frames(5)
GuiService.SelectedObject = X
frames(3)
local Selected = GuiService.SelectedObject
log("STATE", X.GuiState.Name, Selected and Selected.Name or "nil")
GuiService.SelectedObject = nil
frames(3)
return table.concat(finish(), "\n")
"##;
    let second = r##"f5 X.SelectionGained
f5 X.GuiState=Hover
f7 STATE Hover X
f8 X.SelectionLost
f8 X.GuiState=Idle"##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), second);
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), second);
}

/// A pseudo UIPageLayout, as a 0.747 client lays it out and turns it (r-engine's st4_page case, two Roblox sessions that
/// agree): its pages from the first, horizontal or vertical with its Padding, like a real one beside it; a wheel turned backward
/// over each shows its next page
#[test]
fn style_pseudo_page_layout_matches_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let case = r##"
-- ST4b pseudo UIPageLayout: a ::UIPageLayout rule on frames of three pages, beside a real UIPageLayout: where the pages lie,
-- after a wheel over each, and its styled values read with GetStyled(name, "::UIPageLayout")
local g = screen("ST4P")
local Sheet = Instance.new("StyleSheet")
Sheet.Parent = g
local Link = Instance.new("StyleLink")
Link.StyleSheet = Sheet
Link.Parent = g
local function rule(sel, props)
	local r = Instance.new("StyleRule")
	r.Selector = sel
	r:SetProperties(props)
	r.Parent = Sheet
end
rule("#P::UIPageLayout", { TweenTime = 0.1 })
rule("#V::UIPageLayout", { FillDirection = Enum.FillDirection.Vertical, Padding = UDim.new(0, 10), TweenTime = 0.1 })
local function pages(name, x)
	local P = make("Frame", g, { Name = name, Position = UDim2.fromOffset(x, 100), Size = UDim2.fromOffset(150, 80), ClipsDescendants = true })
	for i, n in { "A", "B", "C" } do
		make("Frame", P, { Name = n, LayoutOrder = i, Size = UDim2.fromScale(1, 1) })
	end
	return P
end
local P = pages("P", 50)
local V = pages("V", 250)
local R = pages("R", 450)
local Real = Instance.new("UIPageLayout")
Real.TweenTime = 0.1
Real.Parent = R
local function where(label)
	local Parts = {}
	for _, F in { P, V, R } do
		local Each = {}
		for _, n in { "A", "B", "C" } do
			local c = F[n]
			table.insert(Each, string.format("%s(%g,%g %gx%g)", n, c.AbsolutePosition.X - F.AbsolutePosition.X, c.AbsolutePosition.Y - F.AbsolutePosition.Y, c.AbsoluteSize.X, c.AbsoluteSize.Y))
		end
		table.insert(Parts, F.Name .. " " .. table.concat(Each, " "))
	end
	log("WHERE " .. label, table.concat(Parts, " | "))
end
frames(3)
where("start")
local ok, err = pcall(function()
	log("styled", tostring(P:GetStyled("TweenTime", "::UIPageLayout")), tostring(V:GetStyled("FillDirection", "::UIPageLayout")), tostring(V:GetStyled("ScrollWheelInputEnabled", "::UIPageLayout")))
end)
if not ok then log("styled error", err) end
for _, F in { P, V, R } do
	local Center = F.AbsolutePosition + F.AbsoluteSize / 2
	move(Center.X, Center.Y)
	frames(2)
	-- (VirtualInputManager:SendMouseWheelEvent(x, y, false, game) in the capture: the wheel turned backward)
	table.insert(Pending, { type = "wheel", x = Center.X, y = Center.Y, notches = -1 })
	frames(20)
	where("wheel over " .. F.Name)
end
log("CurrentPage of the real one", Real.CurrentPage and Real.CurrentPage.Name or "nil")
move(10, 10)
frames(2)
return table.concat(finish(), "\n")
"##;
    let client = r##"f2 WHERE start P A(0,0 150x80) B(150,0 150x80) C(300,0 150x80) | V A(0,0 150x80) B(0,90 150x80) C(0,180 150x80) | R A(0,0 150x80) B(150,0 150x80) C(300,0 150x80)
f2 styled 0.10000000149011612 Enum.FillDirection.Vertical true
f24 WHERE wheel over P P A(-150,0 150x80) B(0,0 150x80) C(150,0 150x80) | V A(0,0 150x80) B(0,90 150x80) C(0,180 150x80) | R A(0,0 150x80) B(150,0 150x80) C(300,0 150x80)
f46 WHERE wheel over V P A(-150,0 150x80) B(0,0 150x80) C(150,0 150x80) | V A(0,-90 150x80) B(0,0 150x80) C(0,90 150x80) | R A(0,0 150x80) B(150,0 150x80) C(300,0 150x80)
f68 WHERE wheel over R P A(-150,0 150x80) B(0,0 150x80) C(150,0 150x80) | V A(0,-90 150x80) B(0,0 150x80) C(0,90 150x80) | R A(-150,0 150x80) B(0,0 150x80) C(150,0 150x80)
f68 CurrentPage of the real one B"##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), client);
}

/// Press with stacked objects, as a 0.747 client gives it (ST0's st_states2 case, two Roblox sessions): a label over a
/// button and an Active frame over a button are both Press, a higher ScreenGui's frame takes the input, a clipped-out part
/// hovers nothing, a ScrollingFrame and its button are both Hover, each with its :Hover / :Press style.
#[test]
fn style_states_stacked_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let case = r##"
-- ST0 states 2: who gets Press when objects overlap, ZIndex, clipping, scrolling frames, a Modal / Active blocker, touch
local g = screen("ST2")
local Sheet = Instance.new("StyleSheet")
Sheet.Parent = g
local Link = Instance.new("StyleLink")
Link.StyleSheet = Sheet
Link.Parent = g
local function rule(sel, props)
	local r = Instance.new("StyleRule")
	r.Selector = sel
	r:SetProperties(props)
	r.Parent = Sheet
	return r
end
rule(":Hover", { BackgroundTransparency = 0.25 })
rule(":Press", { BackgroundTransparency = 0.5 })
-- a label (Active false) over a button
local Btn = make("TextButton", g, { Name = "Btn", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 50), ZIndex = 1 })
local Lab = make("TextLabel", g, { Name = "Lab", Position = UDim2.fromOffset(120, 110), Size = UDim2.fromOffset(40, 30), ZIndex = 2 })
-- an Active frame over a button
local Btn2 = make("TextButton", g, { Name = "Btn2", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 50), ZIndex = 1 })
local Cover = make("Frame", g, { Name = "Cover", Position = UDim2.fromOffset(320, 110), Size = UDim2.fromOffset(40, 30), ZIndex = 2, Active = true })
-- a button clipped by its parent
local Clip = make("Frame", g, { Name = "Clip", Position = UDim2.fromOffset(500, 100), Size = UDim2.fromOffset(50, 50), ClipsDescendants = true })
local Out = make("TextButton", Clip, { Name = "Out", Position = UDim2.fromOffset(30, 0), Size = UDim2.fromOffset(60, 50) })
-- a scrolling frame with a button
local Scroll = make("ScrollingFrame", g, { Name = "Scroll", Position = UDim2.fromOffset(100, 300), Size = UDim2.fromOffset(150, 100), CanvasSize = UDim2.fromOffset(0, 300) })
local Inner = make("TextButton", Scroll, { Name = "Inner", Position = UDim2.fromOffset(10, 10), Size = UDim2.fromOffset(60, 30) })
-- a second screen gui with higher DisplayOrder over Btn's right half
local g2 = screen("ST2b", { DisplayOrder = 5 })
local Link2 = Instance.new("StyleLink")
Link2.StyleSheet = Sheet
Link2.Parent = g2
local Over = make("Frame", g2, { Name = "Over", Position = UDim2.fromOffset(180, 100), Size = UDim2.fromOffset(60, 50) })
local Objects = { Btn, Lab, Btn2, Cover, Clip, Out, Scroll, Inner, Over }
for _, o in Objects do
	connect(o.Changed, function(p)
		if p == "GuiState" then
			log(o.Name .. ".GuiState=" .. o.GuiState.Name)
		end
	end)
end
local function state(label)
	local parts = {}
	for _, o in Objects do
		if o.GuiState ~= Enum.GuiState.Idle then
			table.insert(parts, string.format("%s=%s/bt%g", o.Name, o.GuiState.Name, o:GetStyled("BackgroundTransparency")))
		end
	end
	log("STATE " .. label .. " " .. table.concat(parts, " "))
end
local function click(x, y, label)
	move(x, y)
	frames(2)
	state(label .. " hover")
	button(true)
	frames(2)
	state(label .. " down")
	button(false)
	frames(2)
	state(label .. " up")
end
move(10, 10)
frames(2)
click(140, 125, "label over button")
click(110, 105, "button beside the label")
click(340, 125, "active frame over button")
click(210, 125, "frame of a higher gui over button")
click(560, 125, "clipped part of a button")
click(520, 125, "visible part of a clipped button")
click(130, 325, "button in a scrolling frame")
click(200, 380, "scrolling frame")
move(10, 10)
frames(2)
state("away")
return table.concat(finish(), "\n")
"##;
    let client = r##"f2 Lab.GuiState=Hover
f2 Btn.GuiState=Hover
f3 STATE label over button hover Btn=Hover/bt0.25 Lab=Hover/bt0.25
f4 Lab.GuiState=Press
f4 Btn.GuiState=Press
f5 STATE label over button down Btn=Press/bt0.5 Lab=Press/bt0.5
f6 Lab.GuiState=Hover
f6 Btn.GuiState=Hover
f7 STATE label over button up Btn=Hover/bt0.25 Lab=Hover/bt0.25
f8 Lab.GuiState=Idle
f9 STATE button beside the label hover Btn=Hover/bt0.25
f10 Btn.GuiState=Press
f11 STATE button beside the label down Btn=Press/bt0.5
f12 Btn.GuiState=Hover
f13 STATE button beside the label up Btn=Hover/bt0.25
f14 Btn.GuiState=Idle
f14 Cover.GuiState=Hover
f14 Btn2.GuiState=Hover
f15 STATE active frame over button hover Btn2=Hover/bt0.25 Cover=Hover/bt0.25
f16 Cover.GuiState=Press
f16 Btn2.GuiState=Press
f17 STATE active frame over button down Btn2=Press/bt0.5 Cover=Press/bt0.5
f18 Cover.GuiState=Hover
f18 Btn2.GuiState=Hover
f19 STATE active frame over button up Btn2=Hover/bt0.25 Cover=Hover/bt0.25
f20 Over.GuiState=Hover
f20 Cover.GuiState=Idle
f20 Btn2.GuiState=Idle
f21 STATE frame of a higher gui over button hover Over=Hover/bt0.25
f22 Over.GuiState=Press
f23 STATE frame of a higher gui over button down Over=Press/bt0.5
f24 Over.GuiState=Hover
f25 STATE frame of a higher gui over button up Over=Hover/bt0.25
f26 Over.GuiState=Idle
f27 STATE clipped part of a button hover 
f29 STATE clipped part of a button down 
f31 STATE clipped part of a button up 
f32 Clip.GuiState=Hover
f33 STATE visible part of a clipped button hover Clip=Hover/bt0.25
f34 Clip.GuiState=Press
f35 STATE visible part of a clipped button down Clip=Press/bt0.5
f36 Clip.GuiState=Hover
f37 STATE visible part of a clipped button up Clip=Hover/bt0.25
f38 Clip.GuiState=Idle
f38 Inner.GuiState=Hover
f38 Scroll.GuiState=Hover
f39 STATE button in a scrolling frame hover Scroll=Hover/bt0.25 Inner=Hover/bt0.25
f40 Inner.GuiState=Press
f41 STATE button in a scrolling frame down Scroll=Hover/bt0.25 Inner=Press/bt0.5
f42 Inner.GuiState=Hover
f43 STATE button in a scrolling frame up Scroll=Hover/bt0.25 Inner=Hover/bt0.25
f44 Inner.GuiState=Idle
f45 STATE scrolling frame hover Scroll=Hover/bt0.25
f46 Scroll.GuiState=Press
f47 STATE scrolling frame down Scroll=Press/bt0.5
f48 Scroll.GuiState=Hover
f49 STATE scrolling frame up Scroll=Hover/bt0.25
f50 Scroll.GuiState=Idle
f51 STATE away "##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), client);
}

/// GuiState under a finger, as a 0.747 touch client gives it (ST0's st_touch case, a Roblox touch client with device input,
/// two sessions): Press at the touch's begin with no Hover first, Idle when it moves out and Press when it comes back, Idle
/// at its end, with the :Press style each time.
#[test]
fn style_states_touch_match_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", Some(r_engine::client_profile::DeviceKind::Touch));
    let case = r##"
-- ST0 touch: GuiState and state styles under injected touches (a --device-input touch client)
local g = screen("STT")
local Sheet = Instance.new("StyleSheet")
Sheet.Parent = g
local Link = Instance.new("StyleLink")
Link.StyleSheet = Sheet
Link.Parent = g
local function rule(sel, props)
	local r = Instance.new("StyleRule")
	r.Selector = sel
	r:SetProperties(props)
	r.Parent = Sheet
	return r
end
rule(":Hover", { BackgroundTransparency = 0.25 })
rule(":Press", { BackgroundTransparency = 0.5 })
local B = make("TextButton", g, { Name = "B", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 50) })
local F = make("Frame", g, { Name = "F", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 50) })
local Objects = { B, F }
for _, o in Objects do
	connect(o.Changed, function(p)
		if p == "GuiState" then
			log(o.Name .. ".GuiState=" .. o.GuiState.Name)
		end
	end)
end
local function state(label)
	local parts = {}
	for _, o in Objects do
		table.insert(parts, string.format("%s=%s/bt%g", o.Name, o.GuiState.Name, o:GetStyled("BackgroundTransparency")))
	end
	log("STATE " .. label .. " " .. table.concat(parts, " "))
end
frames(2)
state("start")
touch(1, 0, 150, 125)
frames(1)
state("B touch begin +1")
frames(1)
state("B touch begin +2")
touch(1, 1, 160, 130)
frames(2)
state("B touch moved inside")
touch(1, 1, 10, 10)
frames(2)
state("touch moved out")
touch(1, 1, 150, 125)
frames(2)
state("touch moved back")
touch(1, 2, 150, 125)
frames(1)
state("B touch end +1")
frames(2)
state("B touch end +3")
touch(2, 0, 350, 125)
frames(2)
state("F touch begin")
touch(2, 2, 350, 125)
frames(2)
state("F touch end")
frames(10)
state("later")
return table.concat(finish(), "\n")
"##;
    let client = r##"f1 STATE start B=Idle/bt0 F=Idle/bt0
f2 B.GuiState=Press
f2 STATE B touch begin +1 B=Press/bt0.5 F=Idle/bt0
f3 STATE B touch begin +2 B=Press/bt0.5 F=Idle/bt0
f5 STATE B touch moved inside B=Press/bt0.5 F=Idle/bt0
f6 B.GuiState=Idle
f7 STATE touch moved out B=Idle/bt0 F=Idle/bt0
f8 B.GuiState=Press
f9 STATE touch moved back B=Press/bt0.5 F=Idle/bt0
f10 B.GuiState=Idle
f10 STATE B touch end +1 B=Idle/bt0 F=Idle/bt0
f12 STATE B touch end +3 B=Idle/bt0 F=Idle/bt0
f13 F.GuiState=Press
f14 STATE F touch begin B=Idle/bt0 F=Press/bt0.5
f15 F.GuiState=Idle
f16 STATE F touch end B=Idle/bt0 F=Idle/bt0
f26 STATE later B=Idle/bt0 F=Idle/bt0"##;
    assert_eq!(run_stepping(&lua, &engine, &format!("{STYLE_INPUT_PRELUDE}\ndo\n{case}\nend")), client);
}

/// The helpers of the U01 cases (data/studio/context-action-input.json): the kit's prelude with r-interface's Dispatch for
/// VirtualInputManager; `take` flushes, steps two frames and logs what came since the last one
const CONTEXT_ACTION_PRELUDE: &str = r##"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local GuiService = game:GetService("GuiService")
local CAS = game:GetService("ContextActionService")
local player = Players.LocalPlayer
local PlayerGui = player:WaitForChild("PlayerGui")
local Sink, Pass = Enum.ContextActionResult.Sink, Enum.ContextActionResult.Pass
local Log, Events = {}, {}
local function fmt(v)
	local k = typeof(v)
	if k == "number" then
		return string.format("%g", v)
	elseif k == "EnumItem" then
		return v.Name
	elseif k == "Instance" then
		if v:IsA("InputObject") then
			return string.format("%s %s %s", v.UserInputType.Name, v.KeyCode.Name, v.UserInputState.Name)
		end
		return v.Name
	end
	return tostring(v)
end
local function ev(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	table.insert(Events, table.concat(parts, " "))
end
local function log(line)
	table.insert(Log, line)
end
local function frames(n)
	for _ = 1, n or 1 do
		StepDisplay(1 / 60)
	end
end
local function take(label)
	Flush()
	frames(2)
	Flush()
	local kept = {}
	for _, e in Events do
		-- (as the kit's lines are kept: the wheel's actions going back to 0 drop out)
		if not string.find(e, "^aWheel%.State %-?0$") then
			table.insert(kept, e)
		end
	end
	log(label .. " | " .. table.concat(kept, ", "))
	table.clear(Events)
end
local function watchUIS()
	for _, s in { "InputBegan", "InputChanged", "InputEnded" } do
		UIS[s]:Connect(function(io, gp)
			ev("UIS." .. s, io, "gp=" .. tostring(gp))
		end)
	end
end
local function screen(name)
	local g = Instance.new("ScreenGui")
	g.Name = name
	g.IgnoreGuiInset = true
	g.ScreenInsets = Enum.ScreenInsets.None
	g.ResetOnSpawn = false
	g.Parent = PlayerGui
	return g
end
local function make(class, parent, props)
	local o = Instance.new(class)
	for k, v in props or {} do
		o[k] = v
	end
	o.Parent = parent
	return o
end
local function move(x, y)
	Dispatch({ type = "move", x = x, y = y })
end
local function button(down, x, y, b)
	Dispatch({ type = if down then "down" else "up", x = x, y = y, button = (b or 0) + 1 })
end
local function key(down, code)
	Dispatch({ type = "key", key = code.Name, down = down })
end
local function wheel(x, y, forward)
	Dispatch({ type = "wheel", x = x, y = y, notches = if forward then 1 else -1 })
end
local function tap(label, code)
	key(true, code)
	take(label .. " down")
	key(false, code)
	take(label .. " up")
end
"##;

/// Runs U01 case `name` of data/studio/context-action-input.json (the kit's lines, two 0.747 sessions agreeing) in an 800 x 600
/// keyboard-and-mouse play client with `body` mirroring the kit's case, and compares the logs line by line
fn context_action_case(name: &str, body: &str) -> Result<(), String> {
    context_action_case_skipping(name, &[], body)
}

/// [`context_action_case`], the lines whose label is one of `skip` left out on both sides (a known difference, named where it
/// is skipped)
fn context_action_case_skipping(name: &str, skip: &[&str], body: &str) -> Result<(), String> {
    context_action_case_dropping(name, skip, &[], body)
}

/// [`context_action_case_skipping`], the events that start with one of `drop` left out of every line on both sides (a known
/// difference, named where it is dropped)
fn context_action_case_dropping(name: &str, skip: &[&str], drop: &[&str], body: &str) -> Result<(), String> {
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/context-action-input.json")).expect("context-action-input.json");
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    let source = format!("{CONTEXT_ACTION_PRELUDE}\nResult = (function()\n{body}\nreturn Log\nend)()\n");
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    hooks(&lua, &engine, &env).expect("hooks");
    let function = lua.load(source).set_name("=Test").set_environment(env.clone()).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("{name}: script failed: {message}");
    }
    let kept = |line: &String| !skip.iter().any(|label| line.split(" | ").next() == Some(*label));
    let dropped = |line: String| match line.split_once(" | ") {
        Some((label, events)) if !drop.is_empty() => {
            let events: Vec<&str> = events.split(", ").filter(|event| !drop.iter().any(|prefix| event.starts_with(prefix))).collect();
            format!("{label} | {}", events.join(", "))
        }
        _ => line,
    };
    let got: Vec<String> = env.raw_get::<LuaTable>("Result").expect("Result").sequence_values::<String>().map(|l| l.unwrap()).filter(kept).map(dropped).collect();
    let client: Vec<String> = data["cases"][name].as_array().expect("case").iter().map(|l| l.as_str().unwrap().to_string()).filter(kept).map(dropped).collect();
    if let Ok(dir) = std::env::var("CONTEXT_ACTION_DUMP") {
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.txt")), got.join("\n"));
    }
    if let Some(line) = (0..got.len().max(client.len())).find(|&i| got.get(i) != client.get(i)) {
        let from = line.saturating_sub(4);
        let context = |log: &[String]| log[from.min(log.len())..(line + 4).min(log.len())].join("\n");
        return Err(format!("{name}: line {} differs\n--- r-interface:\n{}\n--- client:\n{}", line + 1, context(&got), context(&client)));
    }
    Ok(())
}

/// U01: a bound action, a selected button and a focused TextBox stacked, as a 0.747 client delivers keys, mouse buttons, the
/// wheel and a pad's buttons (the kit's stack.luau): the GUI first (a focused TextBox a keyboard's keys, not a pad's or the wheel;
/// a selected button its Return and ButtonA, a selection its D-pad), then the bindings, before the legacy Mouse and
/// UserInputService; what a binding sinks reaches neither the legacy Mouse's button, wheel and key events nor an InputAction; a
/// key released after the focus ended goes to the bindings; a click elsewhere runs them before the TextBox's FocusLost.
#[test]
fn context_actions_get_what_the_gui_leaves() {
    let result = context_action_case(
        "stack",
        r##"
local T = Enum.UserInputType
local KC = Enum.KeyCode
frames(10)
watchUIS()
local Mouse = player:GetMouse()
for _, s in { "Button1Down", "Button1Up", "Button2Down", "Button2Up", "WheelForward", "WheelBackward", "KeyDown", "KeyUp" } do
	Mouse[s]:Connect(function(a)
		ev("Mouse." .. s .. (if type(a) == "string" then " " .. a else ""))
	end)
end
local context = make("InputContext", PlayerGui, { Name = "Ctx" })
local function action(name, kind, code)
	local a = make("InputAction", context, { Name = name, Type = kind })
	make("InputBinding", a, { KeyCode = code })
	a.StateChanged:Connect(function(v)
		ev(name .. ".State " .. fmt(v))
	end)
	return a
end
action("aK", Enum.InputActionType.Bool, KC.K)
action("aRet", Enum.InputActionType.Bool, KC.Return)
action("aLMB", Enum.InputActionType.Bool, KC.MouseLeftButton)
action("aRMB", Enum.InputActionType.Bool, KC.MouseRightButton)
action("aWheel", Enum.InputActionType.Direction1D, KC.MouseWheel)
action("aA", Enum.InputActionType.Bool, KC.ButtonA)
action("aUp", Enum.InputActionType.Bool, KC.DPadUp)
local g = screen("S")
local btn = make("TextButton", g, { Name = "Btn", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 100), Selectable = true })
local box = make("TextBox", g, { Name = "Box", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 100), ClearTextOnFocus = false, Text = "" })
make("ScrollingFrame", g, { Name = "SF", Position = UDim2.fromOffset(100, 300), Size = UDim2.fromOffset(100, 100), CanvasSize = UDim2.fromOffset(0, 400) })
btn.Activated:Connect(function() ev("Btn.Activated") end)
box.Focused:Connect(function() ev("Box.Focused") end)
box.FocusLost:Connect(function(enter) ev("Box.FocusLost " .. tostring(enter)) end)
box:GetPropertyChangedSignal("Text"):Connect(function() ev("Box.Text " .. box.Text) end)
GuiService:GetPropertyChangedSignal("SelectedObject"):Connect(function()
	ev("Selected " .. tostring(GuiService.SelectedObject))
end)
local function bind(result)
	CAS:UnbindAllActions()
	if result == "none" then
		return
	end
	local r = if result == "pass" then Pass else Sink
	for _, item in { KC.K, KC.Return, T.MouseButton1, T.MouseButton2, T.MouseWheel, KC.ButtonA, KC.DPadUp } do
		CAS:BindAction(item.Name, function(name, state)
			ev(`CAS.{name}:{state.Name}`)
			return r
		end, false, item)
	end
end
local function padTap(label, code)
	key(true, code)
	take(label .. " down")
	key(false, code)
	take(label .. " up")
end
frames(5)
table.clear(Events)
for _, result in { "none", "pass", "sink" } do
	bind(result)
	GuiService.SelectedObject = btn
	take(`{result} select`)
	tap(`{result} selected: Return`, KC.Return)
	tap(`{result} selected: K`, KC.K)
	padTap(`{result} selected: A`, KC.ButtonA)
	padTap(`{result} selected: DPadUp`, KC.DPadUp)
	log(`{result} still selected: {tostring(GuiService.SelectedObject)}`)
	GuiService.SelectedObject = btn
	box:CaptureFocus()
	take(`{result} selected + focus`)
	tap(`{result} selected + focused: K`, KC.K)
	padTap(`{result} selected + focused: A`, KC.ButtonA)
	tap(`{result} selected + focused: Return`, KC.Return)
	box:ReleaseFocus()
	GuiService.SelectedObject = nil
	take(`{result} cleared`)
end
-- (the kit's mouse sits where its phase B starts; r-interface's has not come in yet)
move(600, 450)
take("")
table.remove(Log)
for _, result in { "none", "pass", "sink" } do
	bind(result)
	box:CaptureFocus()
	take(`{result} focus`)
	tap(`{result} focused: K`, KC.K)
	padTap(`{result} focused: A`, KC.ButtonA)
	wheel(600, 450, true)
	take(`{result} focused: wheel over nothing`)
	key(true, KC.K)
	take(`{result} focused: K down`)
	box:ReleaseFocus()
	take(`{result} release focus`)
	key(false, KC.K)
	take(`{result} after: K up`)
	key(true, KC.K)
	take(`{result} K down`)
	box:CaptureFocus()
	take(`{result} capture focus`)
	key(false, KC.K)
	take(`{result} focused: K up`)
	key(true, KC.ButtonA)
	take(`{result} focused: A down`)
	box:ReleaseFocus()
	take(`{result} release focus 2`)
	key(false, KC.ButtonA)
	take(`{result} after: A up`)
	key(true, KC.Return)
	take(`{result} Return down`)
	box:CaptureFocus()
	take(`{result} capture focus 3`)
	key(false, KC.Return)
	take(`{result} focused: Return up`)
	button(true, 600, 450, 0)
	take(`{result} focused: click over nothing down`)
	button(false, 600, 450, 0)
	take(`{result} click over nothing up`)
	box:ReleaseFocus()
	take(`{result} end B`)
end
for _, result in { "none", "pass", "sink" } do
	bind(result)
	for _, spot in { { "nothing", 600, 450 }, { "SF", 150, 350 }, { "Btn", 150, 150 }, { "Box", 350, 150 } } do
		local name, x, y = spot[1], spot[2], spot[3]
		move(x, y)
		take(`{result} {name}: move`)
		button(true, x, y, 0)
		take(`{result} {name}: left down`)
		button(false, x, y, 0)
		take(`{result} {name}: left up`)
		button(true, x, y, 1)
		take(`{result} {name}: right down`)
		button(false, x, y, 1)
		take(`{result} {name}: right up`)
		wheel(x, y, true)
		take(`{result} {name}: wheel forward`)
		wheel(x, y, false)
		take(`{result} {name}: wheel back`)
	end
	box:ReleaseFocus()
	move(600, 450)
	take(`{result} end C`)
end
CAS:UnbindAllActions()
"##,
    );
    if let Err(message) = result {
        panic!("{message}");
    }
}

/// U01: with a button selected, which navigation inputs the bindings still get (the kit's stack2.luau, two 0.747 sessions): the
/// selection takes the presses of the arrows, WASD, the D-pad and Thumbstick1, and ButtonSelect's when it acts; their releases but
/// the D-pad's go on; KeypadEnter activates nothing; Thumbstick1 is processed only while the navigation holds it (a selection made
/// and not cleared since), Thumbstick2 never. A selected button's Left release reads unprocessed and reaches the bindings, as
/// R100-NAV measured for every arrow key and WASD.
#[test]
fn context_actions_meet_a_selection_as_in_a_client() {
    let skip: [&str; 0] = [];
    let result = context_action_case_skipping(
        "stack2",
        &skip,
        r##"
local KC = Enum.KeyCode
frames(10)
watchUIS()
local Mouse = player:GetMouse()
for _, s in { "KeyDown", "KeyUp" } do
	Mouse[s]:Connect(function(a)
		ev("Mouse." .. s .. " " .. a)
	end)
end
local context = make("InputContext", PlayerGui, { Name = "Ctx" })
for _, code in { KC.Left, KC.Up, KC.W, KC.KeypadEnter, KC.ButtonB, KC.ButtonX, KC.ButtonSelect, KC.DPadRight } do
	local a = make("InputAction", context, { Name = "a" .. code.Name, Type = Enum.InputActionType.Bool })
	make("InputBinding", a, { KeyCode = code })
	a.StateChanged:Connect(function(v)
		ev("a" .. code.Name .. ".State " .. tostring(v))
	end)
end
local g = screen("S")
local one = make("TextButton", g, { Name = "One", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 100) })
local two = make("TextButton", g, { Name = "Two", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 100) })
for _, b in { one, two } do
	b.Activated:Connect(function()
		ev(b.Name .. ".Activated")
	end)
end
GuiService:GetPropertyChangedSignal("SelectedObject"):Connect(function()
	ev("Selected " .. tostring(GuiService.SelectedObject))
end)
local function bind(result)
	CAS:UnbindAllActions()
	if result == "none" then
		return
	end
	local r = if result == "pass" then Pass else Sink
	for _, item in { KC.Left, KC.Up, KC.W, KC.KeypadEnter, KC.ButtonB, KC.ButtonX, KC.ButtonSelect, KC.DPadRight, KC.Thumbstick1, KC.Thumbstick2 } do
		CAS:BindAction(item.Name, function(name, state, io)
			ev(`CAS.{name}:{state.Name}`, io)
			return r
		end, false, item)
	end
end
local function padTap(label, code)
	key(true, code)
	take(label .. " down")
	key(false, code)
	take(label .. " up")
end
local function stick(x, y, code)
	Dispatch({ type = "stick", x = x, y = y, stick = if code == KC.Thumbstick2 then 2 else 1 })
end
frames(5)
table.clear(Events)
for _, selected in { false, true } do
	for _, result in { "none", "pass", "sink" } do
		bind(result)
		local label = (if selected then "selected " else "nothing selected ") .. result
		local function reselect()
			if selected then
				GuiService.SelectedObject = one
			else
				GuiService.SelectedObject = nil
			end
			take(label .. " select")
		end
		reselect()
		tap(label .. ": Left", KC.Left)
		reselect()
		tap(label .. ": Up", KC.Up)
		reselect()
		tap(label .. ": W", KC.W)
		reselect()
		tap(label .. ": KeypadEnter", KC.KeypadEnter)
		reselect()
		padTap(label .. ": ButtonB", KC.ButtonB)
		reselect()
		padTap(label .. ": ButtonX", KC.ButtonX)
		reselect()
		padTap(label .. ": DPadRight", KC.DPadRight)
		reselect()
		stick(0.9, 0)
		take(label .. ": stick right")
		stick(0, 0)
		take(label .. ": stick rest")
		stick(0, 0.5, KC.Thumbstick2)
		take(label .. ": stick 2")
		stick(0, 0, KC.Thumbstick2)
		take(label .. ": stick 2 rest")
		reselect()
		padTap(label .. ": ButtonSelect", KC.ButtonSelect)
	end
end
GuiService.SelectedObject = nil
CAS:UnbindAllActions()
"##,
    );
    if let Err(message) = result {
        panic!("{message}");
    }
}

/// The kit's VirtualInputManager calls and `connect` for the U-CAS-NAV-CANCEL cases, which then read as the kit's
const NAV_KIT_SHIM: &str = r##"
local function connect(signal, fn)
	signal:Connect(fn)
end
local VIM = {
	HandleGamepadConnect = function() end,
	HandleGamepadDisconnect = function() end,
	HandleGamepadButtonInput = function(_, _, code, value)
		key(value == 1, code)
	end,
	HandleGamepadAxisInput = function(_, _, code, x, y)
		Dispatch({ type = "stick", x = x, y = y, stick = if code == Enum.KeyCode.Thumbstick2 then 2 else 1 })
	end,
}
"##;

/// U01's stack3 (two 0.747 sessions): a selection's start cancels the game's top binding of each navigation key, in the
/// client's order, before SelectedObject's Changed; a moved selection cancels nothing; a script's clear lets them go and the
/// next selection cancels again; a binding made during the selection gets no D-pad press; the destroyed selection moves to the
/// other button with no Cancels, and the navigation keeps holding the stick and the D-pad (U04, SELECTION-DESTROY-RESELECT).
#[test]
fn a_selections_start_cancels_the_navigation_bindings() {
    let after_the_destroy: [&str; 0] = [];
    let body = format!(
        "{NAV_KIT_SHIM}{}",
        r##"
local KC = Enum.KeyCode
VIM:HandleGamepadConnect(0)
frames(10)
watchUIS()
local g = screen("S")
local one = make("TextButton", g, { Name = "One", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 100) })
local two = make("TextButton", g, { Name = "Two", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 100) })
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev("Selected " .. tostring(GuiService.SelectedObject))
end)
local Codes = {
	"Left", "Right", "Up", "Down", "W", "A", "S", "D", "DPadLeft", "DPadRight", "DPadUp", "DPadDown", "Thumbstick1", "Thumbstick2",
	"ButtonA", "ButtonB", "ButtonX", "ButtonY", "ButtonSelect", "ButtonStart", "ButtonL1", "ButtonR1", "ButtonL2", "ButtonR2",
	"ButtonL3", "ButtonR3", "Return", "KeypadEnter", "Escape", "Backspace", "Tab", "Space", "Q", "E",
}
local function bindAll()
	CAS:UnbindAllActions()
	for _, name in Codes do
		CAS:BindAction(name, function(n, s)
			ev(`CAS.{n}:{s.Name}`)
			return Pass
		end, false, KC[name])
	end
end
local function pad(down, code)
	VIM:HandleGamepadButtonInput(0, code, if down then 1 else 0)
end
local function padTap(label, code)
	pad(true, code)
	take(label .. " down")
	pad(false, code)
	take(label .. " up")
end
local function stick(x, y)
	VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, x, y, 0)
end
local function stickTap(label)
	stick(0.9, 0)
	take(label .. " stick right")
	stick(0, 0)
	take(label .. " stick rest")
end
frames(5)
GuiService.SelectedObject = nil
take("start")
bindAll()
take("bound")
stickTap("unselected:")
GuiService.SelectedObject = one
take("select one")
GuiService.SelectedObject = two
take("select two")
GuiService.SelectedObject = nil
take("clear")
stickTap("cleared:")
GuiService.SelectedObject = one
take("select one again")
CAS:BindAction("late", function(n, s)
	ev("CAS.late:" .. s.Name)
	return Pass
end, false, KC.DPadDown)
take("bind late DPadDown")
padTap("late:", KC.DPadDown)
log("selected " .. tostring(GuiService.SelectedObject))
GuiService.SelectedObject = one
take("select one 3")
one:Destroy()
take("destroy the selected one")
frames(3)
take("after the destroy")
log("selected " .. tostring(GuiService.SelectedObject))
stickTap("dropped:")
padTap("dropped: DPadRight", KC.DPadRight)
tap("dropped: Left", KC.Left)
bindAll()
take("bound after the drop")
GuiService.SelectedObject = two
take("select two after the drop")
GuiService.SelectedObject = nil
take("clear 2")
stickTap("cleared 2:")
CAS:UnbindAllActions()
"##
    );
    if let Err(message) = context_action_case_skipping("stack3", &after_the_destroy, &body) {
        panic!("{message}");
    }
}

/// U-CAS-NAV-CANCEL's nav4 (two 0.747 sessions): the Cancels come inside the write, their handlers reading the new selection,
/// with no gamepad connected too, for ButtonSelect's pick and GuiService:Select alike; only each key's top binding gets one; a
/// binding of several keys, a UserInputType or a PlayerActions item gets one for each key; a handler's binds and unbinds count;
/// GuiNavigationEnabled false starts none and holds nothing; a binding made during the selection gets no D-pad press whatever
/// its priority; a selection gone with its object lets the inputs go, and the next selection cancels again.
#[test]
fn a_selections_cancels_follow_the_bindings_as_in_a_client() {
    let body = format!(
        "{NAV_KIT_SHIM}{}",
        r##"
local KC = Enum.KeyCode
local Nav = { "ButtonA", "Thumbstick1", "Left", "DPadUp", "DPadDown", "DPadLeft", "Right", "D", "DPadRight", "Up", "A", "W", "S" }
local Others = { "Down", "Thumbstick2", "ButtonB", "Return", "Space" }
frames(5)
GuiService.SelectedObject = nil
watchUIS()
local g = screen("S")
local one = make("TextButton", g, { Name = "One", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 100) })
local two = make("TextButton", g, { Name = "Two", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 100) })
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev("Selected " .. tostring(GuiService.SelectedObject))
end)
local function h(name, state, io)
	if state == Enum.UserInputState.Cancel then
		ev(`CAS.{name}:Cancel sel={tostring(GuiService.SelectedObject)}`)
	else
		ev(`CAS.{name}:{state.Name}`, io)
	end
	return Pass
end
local function bindNamed(list)
	for _, name in list do
		CAS:BindAction(name, h, false, KC[name])
	end
end
local function bindAll()
	CAS:UnbindAllActions()
	bindNamed(Nav)
	bindNamed(Others)
end
local function pad(down, code)
	VIM:HandleGamepadButtonInput(0, code, if down then 1 else 0)
end
local function padTap(label, code)
	pad(true, code)
	take(label .. " down")
	pad(false, code)
	take(label .. " up")
end
local function stickTap(label)
	VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, 0.9, 0, 0)
	take(label .. " stick right")
	VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, 0, 0, 0)
	take(label .. " stick rest")
end
local function choose(label, target)
	GuiService.SelectedObject = target
	ev("(after the write)")
	take(label)
end

bindAll()
take("A bound")
choose("A select one", one)
choose("A select two", two)
choose("A clear", nil)

VIM:HandleGamepadConnect(0)
frames(10)
take("B connected")
choose("B select one", one)
choose("B clear", nil)
padTap("B ButtonSelect pick:", KC.ButtonSelect)
log("B selected " .. tostring(GuiService.SelectedObject))
padTap("B ButtonSelect clear:", KC.ButtonSelect)
log("B selected " .. tostring(GuiService.SelectedObject))
GuiService:Select(g)
ev("(after Select)")
take("B GuiService:Select")
choose("B clear 2", nil)

CAS:UnbindAllActions()
CAS:BindActionAtPriority("lowLeft", h, false, 1000, KC.Left)
CAS:BindActionAtPriority("highLeft", h, false, 3000, KC.Left)
CAS:BindActionAtPriority("highRight", h, false, 3000, KC.Right)
CAS:BindActionAtPriority("lowRight", h, false, 1000, KC.Right)
CAS:BindAction("up1", h, false, KC.Up)
CAS:BindAction("up2", h, false, KC.Up)
take("C bound")
choose("C select one", one)
choose("C clear", nil)

CAS:UnbindAllActions()
CAS:BindAction("keyboard", h, false, Enum.UserInputType.Keyboard)
take("D1 bound")
choose("D1 select one", one)
choose("D1 clear", nil)
CAS:UnbindAllActions()
CAS:BindAction("gamepad", h, false, Enum.UserInputType.Gamepad1)
take("D2 bound")
choose("D2 select one", one)
choose("D2 clear", nil)
CAS:UnbindAllActions()
CAS:BindAction("forward", h, false, Enum.PlayerActions.CharacterForward)
CAS:BindAction("backward", h, false, Enum.PlayerActions.CharacterBackward)
CAS:BindAction("left", h, false, Enum.PlayerActions.CharacterLeft)
CAS:BindAction("jump", h, false, Enum.PlayerActions.CharacterJump)
take("D3 bound")
choose("D3 select one", one)
choose("D3 clear", nil)
CAS:UnbindAllActions()
CAS:BindAction("wasd", h, false, KC.W, KC.A, KC.S, KC.D)
CAS:BindAction("text", h, false, "w", "a")
CAS:BindAction("mouse", h, false, Enum.UserInputType.MouseButton1, Enum.UserInputType.MouseMovement)
take("D4 bound")
choose("D4 select one", one)
choose("D4 clear", nil)

CAS:UnbindAllActions()
bindNamed(Nav)
CAS:BindAction("Left", function(name, state)
	ev(`CAS.Left:{state.Name}`)
	if state == Enum.UserInputState.Cancel then
		CAS:UnbindAction("Right")
		CAS:BindAction("newUp", h, false, KC.Up)
		ev("(Left's handler done)")
	end
	return Pass
end, false, KC.Left)
take("E bound")
choose("E select one", one)
choose("E clear", nil)

bindAll()
GuiService.GuiNavigationEnabled = false
take("F bound, navigation off")
choose("F select one", one)
stickTap("F selected:")
choose("F clear", nil)
GuiService.GuiNavigationEnabled = true
take("F navigation on")

bindAll()
choose("G select one", one)
CAS:BindActionAtPriority("highDPadUp", h, false, 3000, KC.DPadUp)
take("G bound high DPadUp")
padTap("G DPadUp:", KC.DPadUp)
tap("G Down:", KC.Down)
tap("G Up:", KC.Up)
choose("G clear", nil)
take("G cleared")

g:Destroy()
local g2 = screen("S2")
local solo = make("TextButton", g2, { Name = "Solo", Position = UDim2.fromOffset(100, 300), Size = UDim2.fromOffset(100, 100) })
bindAll()
take("H bound")
choose("H select solo", solo)
solo:Destroy()
take("H destroy solo")
frames(3)
take("H after the destroy")
log("H selected " .. tostring(GuiService.SelectedObject))
stickTap("H dropped:")
choose("H nil write", nil)
stickTap("H after the nil write:")
local solo2 = make("TextButton", g2, { Name = "Solo2", Position = UDim2.fromOffset(300, 300), Size = UDim2.fromOffset(100, 100) })
choose("H select solo2", solo2)
choose("H clear", nil)
stickTap("H cleared:")
choose("H select solo2 again", solo2)
choose("H clear 2", nil)
VIM:HandleGamepadDisconnect(0)
frames(5)
CAS:UnbindAllActions()
"##
    );
    if let Err(message) = context_action_case("nav4", &body) {
        panic!("{message}");
    }
}

/// U-CAS-NAV-CANCEL's nav5 (two 0.747 sessions): every KeyCode bound alone shows the navigation's 18 keys in their order; each
/// UserInputType, PlayerActions item and string bound alone gets a Cancel for each key it covers; GuiNavigationEnabled switched
/// during a selection starts no Cancels either way, and the navigation holds the stick and the D-pad only while it is true.
#[test]
fn a_selections_cancels_cover_the_navigation_keys_as_in_a_client() {
    let body = format!(
        "{NAV_KIT_SHIM}{}",
        r##"
local KC = Enum.KeyCode
local Nav = { "ButtonA", "Thumbstick1", "Left", "DPadUp", "DPadDown", "DPadLeft", "Right", "D", "DPadRight", "Up", "A", "W", "S" }
frames(5)
GuiService.SelectedObject = nil
GuiService.GuiNavigationEnabled = true
VIM:HandleGamepadConnect(0)
frames(10)
watchUIS()
local g = screen("S")
local one = make("TextButton", g, { Name = "One", Position = UDim2.fromOffset(100, 100), Size = UDim2.fromOffset(100, 100) })
local two = make("TextButton", g, { Name = "Two", Position = UDim2.fromOffset(300, 100), Size = UDim2.fromOffset(100, 100) })
connect(GuiService:GetPropertyChangedSignal("SelectedObject"), function()
	ev("Selected " .. tostring(GuiService.SelectedObject))
end)
local function h(name, state, io)
	if state == Enum.UserInputState.Cancel then
		ev(`CAS.{name}:Cancel`)
	else
		ev(`CAS.{name}:{state.Name}`, io)
	end
	return Pass
end
local function pad(down, code)
	VIM:HandleGamepadButtonInput(0, code, if down then 1 else 0)
end
local function padTap(label, code)
	pad(true, code)
	take(label .. " down")
	pad(false, code)
	take(label .. " up")
end
local function stickTap(label)
	VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, 0.9, 0, 0)
	take(label .. " stick right")
	VIM:HandleGamepadAxisInput(0, KC.Thumbstick1, 0, 0, 0)
	take(label .. " stick rest")
end
local function choose(label, target)
	GuiService.SelectedObject = target
	take(label)
end

CAS:UnbindAllActions()
for _, code in Enum.KeyCode:GetEnumItems() do
	CAS:BindAction("K" .. code.Name, h, false, code)
end
take("I bound")
choose("I select one", one)
choose("I clear", nil)

local function count(label, input)
	CAS:UnbindAllActions()
	local n = 0
	CAS:BindAction("T", function(_, state)
		if state == Enum.UserInputState.Cancel then
			n += 1
		end
		return Pass
	end, false, input)
	GuiService.SelectedObject = one
	local at = n
	GuiService.SelectedObject = nil
	frames(1)
	return `{label}={at}`
end
local counts = {}
for _, kind in Enum.UserInputType:GetEnumItems() do
	table.insert(counts, count(kind.Name, kind))
end
log("J types " .. table.concat(counts, " "))
table.clear(counts)
for _, action in Enum.PlayerActions:GetEnumItems() do
	table.insert(counts, count(action.Name, action))
end
for _, text in { "w", "a", "W", "\r", " " } do
	table.insert(counts, count(string.format("%q", text), text))
end
log("J actions and strings " .. table.concat(counts, " "))
take("J done")

CAS:UnbindAllActions()
for _, name in Nav do
	CAS:BindAction(name, h, false, KC[name])
end
CAS:BindAction("Down", h, false, KC.Down)
take("F2 bound")
choose("F2 select one", one)
GuiService.GuiNavigationEnabled = false
take("F2 navigation off")
stickTap("F2 off:")
padTap("F2 off: DPadRight", KC.DPadRight)
log("F2 selected " .. tostring(GuiService.SelectedObject))
GuiService.GuiNavigationEnabled = true
take("F2 navigation on")
stickTap("F2 on:")
choose("F2 clear", nil)

GuiService.GuiNavigationEnabled = false
take("F3 navigation off")
choose("F3 select one", one)
stickTap("F3 off:")
GuiService.GuiNavigationEnabled = true
take("F3 navigation on")
stickTap("F3 on:")
choose("F3 clear", nil)
take("F3 cleared")
VIM:HandleGamepadDisconnect(0)
frames(5)
CAS:UnbindAllActions()
"##
    );
    if let Err(message) = context_action_case("nav5", &body) {
        panic!("{message}");
    }
}

/// The E10 kit's helpers beside U01's prelude (parity-backlog/probe/e10-activate: its prelude.luau and cases/common.luau, with
/// r-interface's Dispatch standing in for VirtualInputManager); its cases (data/studio/context-action-activate/*.luau) run after it unchanged
fn activate_case(name: &str, file: &str, (skip, drop): (&[&str], &[&str]), case: &str) -> Result<(), String> {
    const SHIM: &str = r##"
local Conns, Guis = {}, {}
local function connect(signal, fn)
	table.insert(Conns, signal:Connect(fn))
end
local function handler(tag, result)
	return function(name, state, io)
		ev(tag .. ":" .. state.Name)
		return result
	end
end
local VIM = {
	HandleGamepadConnect = function() end,
	HandleGamepadButtonInput = function(_, _, code, value)
		key(value == 1, code)
	end,
}
local function finish()
	CAS:UnbindAllActions()
	for _, c in Conns do
		c:Disconnect()
	end
	for _, g in Guis do
		g:Destroy()
	end
end
"##;
    let common = if case.starts_with("--! common") { include_str!("../../../../data/studio/context-action-activate/common.luau") } else { "" };
    let body = format!("{SHIM}{common}\n{}", case.replace("return finish()", "finish()"));
    context_action_case_dropping(name, skip, drop, &body).map_err(|message| format!("{file}: {message}"))
}

/// E10: MouseButton1 and the keys ContextActionService:BindActivate bound activate the local player's tool as in a 0.747 client
/// (parity-backlog/probe/e10-activate, two sessions alike; r-engine's services/context_actions.rs "Activation"): after the bindings, a
/// bound key pressing MouseButton1 where the mouse is (the GUI under it, MouseButton1's bindings, the tool, the legacy Mouse's
/// Button1Down) before its own legacy and UserInputService events, which a taken click makes processed; the tool the last that came
/// into the character; BindActivate's lists of keys; a pad's bound button. Left out: a client-made tool put into a client-made
/// model that is no character, which a client does not equip and the engine does outside a loopback run (r-engine backlog
/// CLIENT-RUN-NPC-EQUIP), and extra.luau's LastInputTypeChanged (a client ran a key's after its handlers, the engine before them,
/// and a VirtualInputManager move between two keys changed nothing: r-interface backlog KEY-LAST-INPUT-TYPE), and a script's Deactivate
/// and Activate while a bound key is held with no tool to activate (four events in the client, two here: r-engine backlog
/// TOOL-ACTIVATE-HELD).
#[test]
fn bound_keys_and_the_mouse_activate_the_tool_as_in_a_client() {
    let none: (&[&str], &[&str]) = (&[], &[]);
    let cases = [
        ("activate", "activate.luau", none, include_str!("../../../../data/studio/context-action-activate/activate.luau")),
        ("activate_tools", "tools.luau", (&["D in Other"][..], &[][..]), include_str!("../../../../data/studio/context-action-activate/tools.luau")),
        ("activate_gui", "gui.luau", none, include_str!("../../../../data/studio/context-action-activate/gui.luau")),
        ("activate_bind", "bind.luau", none, include_str!("../../../../data/studio/context-action-activate/bind.luau")),
        ("activate_extra", "extra.luau", (&["Deactivate, Activate in script"][..], &["LastInputType "][..]), include_str!("../../../../data/studio/context-action-activate/extra.luau")),
        ("activate_pad", "pad.luau", none, include_str!("../../../../data/studio/context-action-activate/pad.luau")),
    ];
    let failed: Vec<String> = cases.iter().filter_map(|&(name, file, known, case)| activate_case(name, file, known, case).err()).collect();
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// The number keys equip and unequip the local player's tools by hotbar slot (tools/play World input/tool on a 0.747 client: One
/// equips the StarterPack's tool, a click then activates it; the rest measured in a Studio 0.750 Play session): a tool keeps its
/// slot while it is held, its key again unequips it, a slot with no tool and a key with Backpack turned off do nothing, and the
/// tool moves before UserInputService's event, which gets the key unprocessed. A key a ContextActionService binding sinks or a
/// focused TextBox takes equips nothing; a binding that returns Pass, a selected button and a dead Humanoid leave the keys working
#[test]
fn number_keys_equip_the_hotbar_tools_as_in_a_client() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    run(
        &lua,
        &engine,
        r##"
local Player = game:GetService("Players").LocalPlayer
local Backpack = Player:FindFirstChildOfClass("Backpack")
if not Backpack then
	Backpack = Instance.new("Backpack")
	Backpack.Parent = Player
end
local Character = Instance.new("Model")
Instance.new("Humanoid").Parent = Character
local Root = Instance.new("Part")
Root.Name = "HumanoidRootPart"
Root.Anchored = true
Root.Parent = Character
Character.Parent = workspace
Player.Character = Character
local Log = {}
for _, Name in { "A", "B" } do
	local Tool = Instance.new("Tool")
	Tool.Name = Name
	Tool.RequiresHandle = false
	Tool.Equipped:Connect(function() table.insert(Log, "Equipped " .. Name) end)
	Tool.Unequipped:Connect(function() table.insert(Log, "Unequipped " .. Name) end)
	Tool.Activated:Connect(function() table.insert(Log, "Activated " .. Name) end)
	Tool.Parent = Backpack
end
game:GetService("UserInputService").InputBegan:Connect(function(Input, Processed)
	if Input.UserInputType == Enum.UserInputType.Keyboard then
		table.insert(Log, `{Input.KeyCode.Name} {Processed}`)
	end
end)
Dispatch({ type = "move", x = 400, y = 500 })
StepDisplay(1 / 60)
Flush()
local function Take(Label)
	StepDisplay(1 / 60)
	Flush()
	local Held = Character:FindFirstChildOfClass("Tool")
	local Line = `{Label}: {if Held then Held.Name else "nothing"} | {table.concat(Log, ", ")}`
	table.clear(Log)
	return Line
end
local function Press(Key)
	Dispatch({ type = "key", key = Key, down = true })
	Dispatch({ type = "key", key = Key, down = false })
	return Take(Key)
end
local Lines = {}
for _, Key in { "One", "Two", "One", "One", "Three", "Two" } do
	table.insert(Lines, Press(Key))
end
Dispatch({ type = "down", x = 400, y = 500, button = 1 })
Dispatch({ type = "up", x = 400, y = 500, button = 1 })
table.insert(Lines, Take("click"))
local ContextActionService = game:GetService("ContextActionService")
for _, Result in { "Sink", "Pass" } do
	ContextActionService:BindAction("Keys", function(_, State)
		if State == Enum.UserInputState.Begin then
			table.insert(Log, Result)
		end
		return Enum.ContextActionResult[Result]
	end, false, Enum.KeyCode.One)
	table.insert(Lines, Press("One"))
	ContextActionService:UnbindAction("Keys")
end
local Gui = Instance.new("ScreenGui")
Gui.Parent = Player:FindFirstChildOfClass("PlayerGui")
local Box = Instance.new("TextBox")
Box.Size = UDim2.fromOffset(100, 30)
Box.Parent = Gui
Box:CaptureFocus()
table.insert(Lines, Press("Two"))
Box:ReleaseFocus()
local Button = Instance.new("TextButton")
Button.Size = UDim2.fromOffset(100, 30)
Button.Parent = Gui
game:GetService("GuiService").SelectedObject = Button
table.insert(Lines, Press("Two"))
game:GetService("GuiService").SelectedObject = nil
game:GetService("StarterGui"):SetCoreGuiEnabled(Enum.CoreGuiType.Backpack, false)
table.insert(Lines, Press("Two"))
game:GetService("StarterGui"):SetCoreGuiEnabled(Enum.CoreGuiType.Backpack, true)
Character:FindFirstChildOfClass("Humanoid").Health = 0
table.insert(Lines, Press("One"))
table.insert(Lines, Press("One"))
local Joined = table.concat(Lines, "\n")
local Expected = table.concat({
	"One: A | Equipped A, One false",
	"Two: B | Unequipped A, Equipped B, Two false",
	"One: A | Unequipped B, Equipped A, One false",
	"One: nothing | Unequipped A, One false",
	"Three: nothing | Three false",
	"Two: B | Equipped B, Two false",
	"click: B | Activated B",
	"One: B | Sink, One true",
	"One: A | Pass, Unequipped B, Equipped A, One false",
	"Two: A | Two true",
	"Two: B | Unequipped A, Equipped B, Two false",
	"Two: B | Two false",
	"One: A | Unequipped B, Equipped A, One false",
	"One: nothing | Unequipped A, One false",
}, "\n")
assert(Joined == Expected, Joined)
"##,
    );
}

/// The hotbar's slots follow the tools (measured in a Studio 0.750 Play session): a tool equipped before any key keeps the slot it
/// came to, a tool that leaves empties its slot while the others keep theirs, the next tool to come fills the first empty slot,
/// and a new character fills the slots again with its own tools first, then the Backpack's in child order. Past ten tools the
/// rest have no key, and do not move up when a slot empties
#[test]
fn hotbar_slots_fill_in_the_order_tools_come_and_keep_gaps() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    run(
        &lua,
        &engine,
        r##"
local Player = game:GetService("Players").LocalPlayer
local Backpack = Player:FindFirstChildOfClass("Backpack")
if not Backpack then
	Backpack = Instance.new("Backpack")
	Backpack.Parent = Player
end
local function NewCharacter()
	local Character = Instance.new("Model")
	Instance.new("Humanoid").Parent = Character
	local Root = Instance.new("Part")
	Root.Name = "HumanoidRootPart"
	Root.Anchored = true
	Root.Parent = Character
	Character.Parent = workspace
	return Character
end
local Character = NewCharacter()
Player.Character = Character
local Log = {}
local Tools = {}
local function NewTool(Name, Parent)
	local Tool = Instance.new("Tool")
	Tool.Name = Name
	Tool.RequiresHandle = false
	Tool.Equipped:Connect(function() table.insert(Log, "Equipped " .. Name) end)
	Tool.Unequipped:Connect(function() table.insert(Log, "Unequipped " .. Name) end)
	Tool.Parent = Parent
	Tools[Name] = Tool
	return Tool
end
Dispatch({ type = "move", x = 400, y = 500 })
local function Take(Label)
	StepDisplay(1 / 60)
	Flush()
	local Held = Player.Character:FindFirstChildOfClass("Tool")
	local Line = `{Label}: {if Held then Held.Name else "nothing"} | {table.concat(Log, ", ")}`
	table.clear(Log)
	return Line
end
local function Press(Key)
	Dispatch({ type = "key", key = Key, down = true })
	Dispatch({ type = "key", key = Key, down = false })
	return Take(Key)
end
local Lines = {}
-- A on 1 and B on 2; a script equips A before any key is pressed, and A keeps slot 1
NewTool("A", Backpack)
NewTool("B", Backpack)
Character:FindFirstChildOfClass("Humanoid"):EquipTool(Tools.A)
table.insert(Lines, Take("equip A"))
table.insert(Lines, Press("Two"))
table.insert(Lines, Press("Two"))
-- C comes to 3; A leaves, and 1 stays empty while B and C keep 2 and 3
NewTool("C", Backpack)
Tools.A:Destroy()
table.insert(Lines, Take("C in, A gone"))
table.insert(Lines, Press("One"))
table.insert(Lines, Press("Two"))
table.insert(Lines, Press("Three"))
-- the next tool to come fills the empty slot 1
NewTool("D", Backpack)
table.insert(Lines, Press("One"))
table.insert(Lines, Press("Four"))
-- a new character holding E: E on 1, then the Backpack's B and C in child order (D stays with the old character)
local Next = NewCharacter()
NewTool("E", Next)
Player.Character = Next
table.insert(Lines, Take("new character"))
table.insert(Lines, Press("Three"))
table.insert(Lines, Press("Two"))
table.insert(Lines, Press("One"))
-- twelve tools on a new character: Zero has the tenth, and with the first gone One has none
for _, Tool in Tools do
	Tool:Destroy()
end
Player.Character = NewCharacter()
for Index = 1, 12 do
	NewTool("T" .. Index, Backpack)
end
Take("")
table.insert(Lines, Press("Zero"))
Tools.T1:Destroy()
table.insert(Lines, Press("One"))
table.insert(Lines, Press("Two"))
table.insert(Lines, Press("Zero"))
local Joined = table.concat(Lines, "\n")
local Expected = table.concat({
	"equip A: A | Equipped A",
	"Two: B | Unequipped A, Equipped B",
	"Two: nothing | Unequipped B",
	"C in, A gone: nothing | ",
	"One: nothing | ",
	"Two: B | Equipped B",
	"Three: C | Unequipped B, Equipped C",
	"One: D | Unequipped C, Equipped D",
	"Four: D | ",
	"new character: E | Equipped E",
	"Three: C | Unequipped E, Equipped C",
	"Two: B | Unequipped C, Equipped B",
	"One: E | Unequipped B, Equipped E",
	"Zero: T10 | Equipped T10",
	"One: T10 | ",
	"Two: T2 | Unequipped T10, Equipped T2",
	"Zero: T10 | Unequipped T2, Equipped T10",
}, "\n")
assert(Joined == Expected, Joined)
"##,
    );
}

/// The U04 kit's prelude (parity-backlog probe U04-nav/prelude.luau) with r-interface's Dispatch standing in for VirtualInputManager
/// and the test stepping the frames itself; the kit's cases (data/studio/selection/*.luau) run after it unchanged
const SELECTION_PRELUDE: &str = r##"
local Players = game:GetService("Players")
local UIS = game:GetService("UserInputService")
local GuiService = game:GetService("GuiService")
local RunService = game:GetService("RunService")
local LogService = game:GetService("LogService")
local CAS = game:GetService("ContextActionService")
local player = Players.LocalPlayer
local PlayerGui = player:WaitForChild("PlayerGui")
local VIM = {}
function VIM:SendMouseMoveEvent(x, y)
	Dispatch({ type = "move", x = x, y = y })
end
function VIM:SendMouseButtonEvent(x, y, b, down)
	Dispatch({ type = if down then "down" else "up", x = x, y = y, button = b + 1 })
end
function VIM:SendKeyEvent(down, code)
	Dispatch({ type = "key", key = code.Name, down = down })
end
function VIM:HandleGamepadConnect() end
function VIM:HandleGamepadButtonInput(_, code, value)
	Dispatch({ type = "key", key = code.Name, down = value == 1 })
end
function VIM:HandleGamepadAxisInput(_, code, x, y)
	Dispatch({ type = "stick", x = x, y = y, stick = if code == Enum.KeyCode.Thumbstick2 then 2 else 1 })
end
local Frame = 0
local Conns = {}
local Guis = {}
local Log = {}
table.insert(Conns, RunService.Heartbeat:Connect(function()
	Frame += 1
end))
local function fmt(v)
	local k = typeof(v)
	if k == "Vector2" then
		return string.format("(%g,%g)", v.X, v.Y)
	elseif k == "Vector3" then
		return string.format("(%g,%g,%g)", v.X, v.Y, v.Z)
	elseif k == "number" then
		return string.format("%g", v)
	elseif k == "EnumItem" then
		return v.Name
	elseif k == "Instance" then
		if v:IsA("InputObject") then
			return string.format("IO[%s %s %s pos=%s d=%s]", v.UserInputType.Name, v.KeyCode.Name, v.UserInputState.Name, fmt(v.Position), fmt(v.Delta))
		end
		return v.Name
	elseif k == "table" then
		local parts = {}
		for _, x in v do
			table.insert(parts, fmt(x))
		end
		return "[" .. table.concat(parts, ",") .. "]"
	end
	return tostring(v)
end
local Events = {}
local function ev(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	table.insert(Events, table.concat(parts, " "))
end
local function log(...)
	local parts = {}
	for i = 1, select("#", ...) do
		local v = select(i, ...)
		table.insert(parts, type(v) == "string" and v or fmt(v))
	end
	table.insert(Log, table.concat(parts, " "))
end
local function frames(n)
	for _ = 1, n or 1 do
		StepDisplay(1 / 60)
	end
end
local function take(label)
	frames(2)
	log(label .. " | " .. table.concat(Events, ", "))
	table.clear(Events)
end
local function connect(signal, fn)
	table.insert(Conns, signal:Connect(fn))
end
local function watchUIS()
	for _, s in { "InputBegan", "InputChanged", "InputEnded" } do
		connect(UIS[s], function(io, gp)
			ev("UIS." .. s, io, "gp=" .. tostring(gp))
		end)
	end
end
local function screen(name, props)
	local g = Instance.new("ScreenGui")
	g.Name = name or "Probe"
	g.IgnoreGuiInset = true
	g.ScreenInsets = Enum.ScreenInsets.None
	g.ResetOnSpawn = false
	for k, v in props or {} do
		g[k] = v
	end
	g.Parent = PlayerGui
	table.insert(Guis, g)
	return g
end
local function make(class, parent, props)
	local o = Instance.new(class)
	for k, v in props or {} do
		o[k] = v
	end
	o.Parent = parent
	return o
end
local Sink, Pass = Enum.ContextActionResult.Sink, Enum.ContextActionResult.Pass
connect(LogService.MessageOut, function(message, kind)
	if kind == Enum.MessageType.MessageError and not string.find(message, "animation") then
		ev("ERR{" .. string.gsub(string.sub(message, 1, 200), "\n.*", "") .. "}")
	end
end)
local function finish()
	CAS:UnbindAllActions()
	for _, c in Conns do
		c:Disconnect()
	end
	for _, g in Guis do
		g:Destroy()
	end
	return Log
end
-- (each session ran its cases after other jobs: the session's first selection came before them, FIRST-SELECTION-VIM-MOVE in the
-- parity backlog, and so did a connected gamepad)
do
	local w = make("TextButton", screen("Warm"), { Size = UDim2.fromOffset(50, 50) })
	frames(2)
	GuiService.SelectedObject = w
	frames(2)
	GuiService.SelectedObject = nil
	frames(2)
	w.Parent:Destroy()
	frames(2)
	table.clear(Guis)
end
"##;

/// Runs U04 case `name` (data/studio/selection/<name>.luau after [`SELECTION_PRELUDE`]) in an 800 x 600 keyboard-and-mouse play
/// client and compares its lines with the client's (data/studio/selection-input.json, two 0.747 sessions agreeing), the frame
/// marks RS / HB left out on both sides. `mouse`: where the session's earlier jobs left the mouse. Each
/// difference the caller names is left out on both sides: `skip` the lines that start so, `drop` (line start, event start) the
/// events of such lines that start so. SELECTION_DUMP=<dir> writes r-interface's lines.
fn selection_case(name: &str, source: &str, mouse: Option<(f64, f64)>, skip: &[&str], drop: &[(&str, &str)]) -> Result<(), String> {
    let data: Json = serde_json::from_str(include_str!("../../../../data/studio/selection-input.json")).expect("selection-input.json");
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    // (where the session's earlier jobs left the mouse)
    let start = mouse.map(|(x, y)| format!("Dispatch({{ type = \"move\", x = {x}, y = {y} }})\nframes(2)\n")).unwrap_or_default();
    let body = format!("{SELECTION_PRELUDE}\n{start}Result = (function()\n{source}\nend)()\n");
    let script = {
        let mut state = engine.state.borrow_mut();
        let class = engine.reflection.class_id("ModuleScript").unwrap();
        crate::engine::instance::create_named(&mut state, &engine.reflection, class, "Test")
    };
    let env = engine_lua::modules::environment(&lua, &engine, script).expect("environment");
    hooks(&lua, &engine, &env).expect("hooks");
    let function = lua.load(body).set_name("=Test").set_environment(env.clone()).into_function().expect("compile");
    let call = engine_lua::globals::call(&lua, &engine, function, LuaMultiValue::new()).expect("call");
    if let CallOutcome::Failed(message, _) = call.outcome().unwrap() {
        panic!("{name}: script failed: {message}");
    }
    // (the mouse's moves are compared with their Delta: 0 in the client, the mouse free, as in r-interface)
    let marks = |line: String| match line.split_once(" | ") {
        Some((head, events)) => {
            let dropped = |e: &&str| drop.iter().any(|(line_start, event_start)| head.starts_with(line_start) && e.starts_with(event_start));
            let kept: Vec<String> =
                events.split(", ").filter(|e| !e.is_empty() && *e != "RS" && *e != "HB").filter(|e| !dropped(e)).map(str::to_string).collect();
            format!("{head} | {}", kept.join(", "))
        }
        None => line,
    };
    // (a selected object made unselectable stays selected, as documented (GuiObject.Selectable: "setting this to false when a GUI is
    // selected will not deselect it nor change the value of the GuiService.SelectedObject property"): those lines are left out;
    // docs/input.luau checks them)
    let unselectable = |line: &String| line.split(" | ").next().is_some_and(|head| head.contains("unselectable"));
    let kept = |line: &String| !skip.iter().any(|s| line.starts_with(s)) && !unselectable(line);
    let got: Vec<String> = env.raw_get::<LuaTable>("Result").expect("Result").sequence_values::<String>().map(|l| marks(l.unwrap())).filter(kept).collect();
    let client: Vec<String> =
        data["cases"][name].as_array().expect("case").iter().map(|l| marks(l.as_str().unwrap().to_string())).filter(kept).collect();
    if let Ok(dir) = std::env::var("SELECTION_DUMP") {
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.txt")), got.join("\n"));
    }
    if let Some(line) = (0..got.len().max(client.len())).find(|&i| got.get(i) != client.get(i)) {
        let from = line.saturating_sub(3);
        let context = |log: &[String]| log[from.min(log.len())..(line + 3).min(log.len())].join("\n");
        return Err(format!("{name}: line {} differs\n--- r-interface:\n{}\n--- client:\n{}", line + 1, context(&got), context(&client)));
    }
    Ok(())
}

macro_rules! selection_source {
    ($name:literal) => {
        include_str!(concat!("../../../../data/studio/selection/", $name, ".luau"))
    };
}

/// A destroyed selection's own SelectionLost and GuiState Idle: the client moves the selection inside Destroy, before it
/// disconnects the object's handlers; r-interface moves it when the check settles (input/mod.rs settle_selection), after
const DESTROYED_OWN: [&str; 2] = ["S.Lost", "S.GuiState=Idle"];

/// U04 (IN3d): a selection's signals and GuiStates in a 0.747 client's order, the same for a script's write, the D-pad, the
/// stick, ButtonSelect's clear and pick, GuiService:Select and a handler's move: SelectionLost, SelectionGained, SelectedObject's
/// Changed, the old object's Idle and SelectionChanged up its ancestors, then the new object's Hover and SelectionChanged on it and
/// the ancestors not reached yet; what every handler reads; a selected button the mouse leaves turns Idle
#[test]
fn selection_signals_run_in_a_clients_order() {
    if let Err(message) = selection_case("order", selection_source!("order"), None, &[], &[]) {
        panic!("{message}");
    }
}

/// U04: a selected object's Hover and the mouse, as a 0.747 client shows them: Hover from its selection, Idle once the mouse
/// leaves it (selected before or after the mouse came), Hover while the mouse is on it again; a hovered object the D-pad moves
/// the selection from turns Idle
#[test]
fn a_selection_the_mouse_leaves_turns_idle() {
    if let Err(message) = selection_case("hover_leave", selection_source!("hover_leave"), None, &[], &[]) {
        panic!("{message}");
    }
}

/// U04 (IN3f): the gamepad's input in a frame as a 0.747 client takes it: after the keyboard's and the mouse's, one input object
/// after another in the order each first came; a stick's changes one after another come as their last, its return to (0, 0)
/// apart, and a push after the return moves again; Thumbstick2 alike
#[test]
fn gamepad_input_in_a_frame_comes_as_a_clients() {
    for (name, source, mouse) in [("coalesce", selection_source!("coalesce"), Some((780.0, 580.0))), ("coalesce2", selection_source!("coalesce2"), None)] {
        if let Err(message) = selection_case(name, source, mouse, &[], &[]) {
            panic!("{message}");
        }
    }
}

/// U04 (pad and analog residues): the triggers' InputChanged before their InputBegan / InputEnded, to the bindings first (a sink
/// processes it); no gamepad button reaches what the mouse is over, a keyboard's key does; ButtonR2 / L2 / R1 / X select nothing
/// the mouse is over (the r2 case's first line reads whether a gamepad is connected, which an earlier job of its sessions did)
#[test]
fn triggers_and_pad_buttons_match_a_client() {
    for (name, source, skip) in [("trigger", selection_source!("trigger"), &[][..]), ("r2", selection_source!("r2"), &["device "][..])] {
        if let Err(message) = selection_case(name, source, None, skip, &[]) {
            panic!("{message}");
        }
    }
}

/// U04 (SELECTION-DESTROY-RESELECT and IN3's dropped selection): a selection that can no longer be selected (destroyed, unparented,
/// hidden itself or by an ancestor, unselectable, not interactable, wholly off the screen, in a disabled ScreenGui) moves to the
/// selectable object whose centre is nearest, or to nil, with None and no Cancels; checked at the first change of the selected
/// object in a frame and at no other time. Left out: [`DESTROYED_OWN`]; the marks a script fires around the change, before
/// which the client queues the move's signals and r-interface after (it settles at the next read or input); GuiState read in the same
/// step (r-interface's reads the states of before); the NonInteractable a non-interactable object shows, which the client fires after the
/// move and r-interface before; a TextLabel or ImageLabel a script selects from nothing (backlog LABEL-SELECTION-FROM-NIL: the client
/// moved one 140 px from a button to it, kept one 360 px away and a hidden one; r-interface keeps all)
#[test]
fn removed_selections_move_as_a_clients() {
    let destroys = ["kbm destroy", "pad destroy", "destroy S then hide R", "cancels: destroy S (to R)", "cancels: destroy S alone", "parent destroyed"];
    let mut own = Vec::new();
    for line in destroys {
        for event in DESTROYED_OWN {
            own.push((line, event));
        }
    }
    own.extend([("kbm non-interactable", "S.GuiState=NonInteractable"), ("pad non-interactable", "S.GuiState=NonInteractable")]);
    own.extend([("marks around a hide", "mark after")]);
    let labels = ["from nil: a TextLabel", "from nil: TextLabel ->", "from nil: ImageLabel"];
    for (name, source, skip) in [
        ("removal", selection_source!("removal"), &[][..]),
        ("removal2", selection_source!("removal2"), &[][..]),
        ("removal3", selection_source!("removal3"), &[][..]),
        ("validity", selection_source!("validity"), &[][..]),
        ("select_invalid", selection_source!("select_invalid"), &[&labels[..1], &["GuiState read after a removal"][..]].concat()[..]),
        ("edge_from_nil", selection_source!("edge_from_nil"), &labels[1..]),
    ] {
        if let Err(message) = selection_case(name, source, None, skip, &own) {
            panic!("{message}");
        }
    }
}


/// GuiButton.Modal and the mouse lock, as recorded with our own automation tool (docs_input_play_11, two sessions alike): a Modal button
/// on screen frees a mouse LockCenter locks, while MouseBehavior still reads LockCenter; its moves then have no Delta and move the
/// pointer. Hidden, the mouse is locked again, and while the right button is held from a press beside it (docs_input_play_13; one on
/// it leaves the mouse free). LockCurrentPosition holds it either way. (Hidden by a Frame above it or by its
/// ScreenGui, and a copy of it, are this layer's own reading of "visible", not measured.)
#[test]
fn a_modal_button_on_screen_frees_a_mouse_locked_to_the_centre() {
    let (lua, engine) = start(1280.0, 720.0);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local PlayerGui = game:GetService("Players").LocalPlayer.PlayerGui
local Delta
UIS.InputChanged:Connect(function(Input)
	if Input.UserInputType == Enum.UserInputType.MouseMovement then
		Delta = Vector2.new(Input.Delta.X, Input.Delta.Y)
	end
end)
local function Frame()
	TakeInput()
	Flush()
end
-- (one relative move of 60, 0 from where the mouse is after a frame)
local function Expect(Name, Behavior, Locked)
	Frame()
	Frame()
	local Before = UIS:GetMouseLocation()
	Delta = nil
	Dispatch({ type = "move", dx = 60, dy = 0 })
	Frame()
	assert(UIS.MouseBehavior == Behavior, Name .. ": MouseBehavior " .. UIS.MouseBehavior.Name)
	assert(Delta == (if Locked then Vector2.new(60, 0) else Vector2.zero), Name .. ": Delta " .. tostring(Delta))
	local Moved = UIS:GetMouseLocation() - Before
	assert(Moved == (if Locked then Vector2.zero else Vector2.new(60, 0)), Name .. ": the pointer moved " .. tostring(Moved))
end
local Gui = Instance.new("ScreenGui")
local Holder = Instance.new("Frame")
Holder.Size = UDim2.fromOffset(50, 50)
Holder.Parent = Gui
local Button = Instance.new("TextButton")
Button.Size = UDim2.fromOffset(50, 50)
Button.Parent = Holder
Gui.Parent = PlayerGui
local Centre = Enum.MouseBehavior.LockCenter
UIS.MouseBehavior = Centre
Expect("not modal", Centre, true)
Button.Modal = true
Expect("modal", Centre, false)
Button.Visible = false
Expect("hidden", Centre, true)
Button.Visible = true
Expect("shown", Centre, false)
Dispatch({ type = "down", x = 640, y = 360, button = 2 })
Expect("the right button held beside it", Centre, true)
Dispatch({ type = "up", x = 640, y = 360, button = 2 })
Expect("let go", Centre, false)
Dispatch({ type = "down", x = 640, y = 360, button = 1 })
Expect("the left button held beside it", Centre, false)
Dispatch({ type = "up", x = 640, y = 360, button = 1 })
Dispatch({ type = "down", x = 25, y = 25, button = 2 })
Expect("the right button held on it", Centre, false)
Dispatch({ type = "up", x = 25, y = 25, button = 2 })
Holder.Visible = false
Expect("its Frame hidden", Centre, true)
Holder.Visible = true
Gui.Enabled = false
Expect("its ScreenGui off", Centre, true)
Gui.Enabled = true
Expect("on again", Centre, false)
Gui.Parent = nil
Expect("its ScreenGui gone", Centre, true)
-- (a copy comes with Modal on: no write of it happens on screen)
local Copy = Gui:Clone()
Copy.Parent = PlayerGui
Expect("a copy", Centre, false)
Copy.Frame.TextButton:Destroy()
Expect("the copy's button destroyed", Centre, true)
local Folder = Instance.new("Folder")
Gui.Parent = Folder
Folder.Parent = PlayerGui
Expect("in a Folder", Centre, false)
Folder.Parent = nil
Expect("its Folder gone", Centre, true)
Gui.Parent = PlayerGui
local Held = Enum.MouseBehavior.LockCurrentPosition
UIS.MouseBehavior = Held
Expect("LockCurrentPosition", Held, true)
UIS.MouseBehavior = Centre
Expect("LockCenter after it", Centre, false)
UIS.MouseBehavior = Enum.MouseBehavior.Default
Expect("free", Enum.MouseBehavior.Default, false)
"##,
    );
}

/// A mouse that UserInputService.MouseBehavior locks, measured on a 0.747 client (VirtualInputManager's absolute and relative moves
/// on the sim's frame clock, two sessions alike; PLAY-2): the cursor stays where it was locked (LockCenter: it moves to the screen's
/// centre at the lock's first input step, with an InputChanged of no motion even from the centre, and the first input step after
/// that lock fires one where it stayed; LockCurrentPosition neither), each input step with motion fires one InputChanged at that
/// point whose Delta is the frame's relative motion summed, times MouseDeltaSensitivity, and an absolute move none; GetMouseDelta
/// reads the frame's motion while locked and nothing otherwise. The wheel's InputChanged is followed by PointerAction(notches,
/// (0, 0), 0, processed) (at once in an edit session: not measured; a playing client's below), and a stick's change makes the
/// gamepad the last input.
#[test]
fn a_locked_mouse_reports_its_motion_and_the_wheel_its_pointer_action() {
    let (lua, engine) = start(1280.0, 720.0);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local function Frame()
	TakeInput()
	Flush()
end
local Seen = {}
UIS.InputChanged:Connect(function(Input)
	if Input.UserInputType == Enum.UserInputType.MouseMovement then
		table.insert(Seen, `{Input.Position.X},{Input.Position.Y} {Input.Delta.X},{Input.Delta.Y}`)
	end
end)
local Wheels = {}
UIS.PointerAction:Connect(function(Wheel, Pan, Pinch, Sunk)
	table.insert(Wheels, `{Wheel} {Pan.X},{Pan.Y} {Pinch} {Sunk}`)
end)
Dispatch({ type = "move", x = 420, y = 310 })
Frame()
assert(UIS:GetMouseDelta() == Vector2.zero, "a free mouse has no delta")
Seen = {}
UIS.MouseBehavior = Enum.MouseBehavior.LockCurrentPosition
Dispatch({ type = "move", dx = 10, dy = 5 })
Frame()
assert(UIS:GetMouseDelta() == Vector2.new(10, 5), tostring(UIS:GetMouseDelta()))
Dispatch({ type = "move", dx = -3, dy = 7 })
Dispatch({ type = "move", dx = 2, dy = 2 })
Frame()
assert(UIS:GetMouseDelta() == Vector2.new(-1, 9), tostring(UIS:GetMouseDelta()))
Frame()
assert(UIS:GetMouseDelta() == Vector2.zero, "no motion this frame")
Dispatch({ type = "move", x = 500, y = 500 })
Frame()
assert(UIS:GetMouseLocation() == Vector2.new(420, 310), tostring(UIS:GetMouseLocation()))
UIS.MouseBehavior = Enum.MouseBehavior.LockCenter
Frame()
assert(UIS:GetMouseLocation() == Vector2.new(640, 360), tostring(UIS:GetMouseLocation()))
UIS.MouseDeltaSensitivity = 2
Dispatch({ type = "move", dx = 10, dy = 5 })
Frame()
assert(UIS:GetMouseDelta() == Vector2.new(20, 10), tostring(UIS:GetMouseDelta()))
UIS.MouseDeltaSensitivity = 1
UIS.MouseBehavior = Enum.MouseBehavior.Default
Frame()
UIS.MouseBehavior = Enum.MouseBehavior.LockCenter
Frame()
Frame()
local Joined = table.concat(Seen, "|")
assert(Joined == "420,310 10,5|420,310 -1,9|420,310 0,0|640,360 0,0|640,360 20,10|640,360 0,0|640,360 0,0", Joined)
UIS.MouseBehavior = Enum.MouseBehavior.Default
Dispatch({ type = "move", dx = 5, dy = -10 })
Frame()
assert(UIS:GetMouseLocation() == Vector2.new(645, 350) and UIS:GetMouseDelta() == Vector2.zero, tostring(UIS:GetMouseLocation()))
assert(#Seen == 8 and string.sub(Seen[8], 1, 8) == "645,350 ", table.concat(Seen, "|"))
UIS.MouseBehavior = Enum.MouseBehavior.LockCurrentPosition
Frame()
UIS.MouseBehavior = Enum.MouseBehavior.Default
Frame()
assert(#Seen == 8, table.concat(Seen, "|"))
Dispatch({ type = "wheel", x = 400, y = 300, notches = 1 })
Dispatch({ type = "wheel", x = 400, y = 300, notches = -2 })
Flush()
Joined = table.concat(Wheels, "|")
assert(Joined == "1 0,0 0 false|-2 0,0 0 false", Joined)
local Last = {}
UIS.LastInputTypeChanged:Connect(function(Type)
	table.insert(Last, Type.Name)
end)
Dispatch({ type = "stick", x = 0, y = 1 })
Frame()
assert(table.concat(Last, ",") == "Gamepad1", table.concat(Last, ","))
"##,
    );
}

/// `r-interface play`'s window held right and dragged, the events it sends ([`crate::play::window::locked_motion`]) taken as the client
/// takes them: Roblox's camera (CameraInput) locks the mouse with LockCurrentPosition while right is held and turns by each
/// MouseMovement InputChanged's Delta, so the window's motion has to come as Delta at the point the drag began, the mouse
/// staying there. The window sent the held point moved by the motion, an absolute move, which a locked client turns into no
/// Delta, so a right-drag in the window never orbited the camera.
#[cfg(feature = "desktop")]
#[test]
fn the_play_windows_right_drag_turns_a_locked_camera() {
    let (lua, engine) = start(1280.0, 720.0);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
shared.Turned = Vector2.zero
shared.Seen = {}
UIS.InputBegan:Connect(function(Input)
	if Input.UserInputType == Enum.UserInputType.MouseButton2 then
		UIS.MouseBehavior = Enum.MouseBehavior.LockCurrentPosition
	end
end)
UIS.InputChanged:Connect(function(Input)
	if Input.UserInputType == Enum.UserInputType.MouseMovement and UIS.MouseBehavior ~= Enum.MouseBehavior.Default then
		shared.Turned += Vector2.new(Input.Delta.X, Input.Delta.Y)
		table.insert(shared.Seen, `{Input.Position.X},{Input.Position.Y}`)
	end
end)
Dispatch({ type = "move", x = 900, y = 330 })
TakeInput()
Flush()
Dispatch({ type = "down", x = 900, y = 330, button = 2 })
TakeInput()
Flush()
assert(UIS.MouseBehavior == Enum.MouseBehavior.LockCurrentPosition, UIS.MouseBehavior.Name)
"##,
    );
    // a window showing the 1280x720 view at 2560x1440 (a GUI pixel two of its): twelve frames of raw motion, 20 right and 8 up
    let input = super::get(&engine).unwrap();
    for _ in 0..12 {
        let event = crate::play::window::locked_motion(egui::vec2(20.0, -8.0), 1280.0 / 2560.0);
        input.dispatch(&lua, &engine, &event).unwrap();
        run(&lua, &engine, "TakeInput() Flush()");
    }
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local Turned, Seen = shared.Turned, shared.Seen
assert(Turned == Vector2.new(120, -48), `the camera turned by {Turned}`)
assert(#Seen == 12 and Seen[1] == "900,330" and Seen[12] == "900,330", table.concat(Seen, "|"))
assert(UIS:GetMouseLocation() == Vector2.new(900, 330), tostring(UIS:GetMouseLocation()))
"##,
    );
}

/// A playing client's wheel, measured on a 0.747 client (VirtualInputManager's wheel on the sim's frame clock, four takes alike;
/// PLAY-2): its InputChanged runs at the frame's input step and its PointerAction after that frame's render-step bindings (one
/// at RenderPriority.Last + 1 too), before PreRender, so Roblox's camera, which zooms by it in its binding, zooms a frame later.
#[test]
fn a_playing_clients_wheel_fires_pointer_action_after_the_bindings() {
    let (lua, engine) = start_with(1280.0, 720.0, "play", None);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local RunService = game:GetService("RunService")
local Order = {}
UIS.InputChanged:Connect(function(Input)
	if Input.UserInputType == Enum.UserInputType.MouseWheel then
		table.insert(Order, "wheel " .. Input.Position.Z)
	end
end)
UIS.PointerAction:Connect(function(Wheel, Pan, Pinch, Sunk)
	table.insert(Order, `pointer {Wheel} {Pan.X},{Pan.Y} {Pinch} {Sunk}`)
end)
RunService:BindToRenderStep("Last", Enum.RenderPriority.Last.Value + 1, function()
	table.insert(Order, "binding")
end)
RunService.PreRender:Connect(function()
	table.insert(Order, "prerender")
end)
Dispatch({ type = "wheel", x = 400, y = 300, notches = 1 })
Dispatch({ type = "wheel", x = 400, y = 300, notches = -2 })
Flush()
StepDisplay(1 / 60)
StepDisplay(1 / 60)
local Joined = table.concat(Order, ",")
assert(Joined == "wheel 1,wheel -2,binding,pointer 1 0,0 0 false,pointer -2 0,0 0 false,prerender,binding,prerender", Joined)
"##,
    );
}

/// A BillboardGui in the PlayerGui, adorned to a part 20 studs before a scripted camera, gets the mouse as a client gives
/// it (world.rs): its 200 x 100 rect centred on the screen at (300, 250); hovering its button enters and leaves it, a
/// click activates it and is processed; an Active ScreenGui object over it keeps the click (an inactive one does not); a
/// BillboardGui that is not Active, or whose adornee is out of the Workspace, gets nothing; an AlwaysOnTop one is above a
/// nearer one that is not, which is above the farther once neither is.
#[test]
fn billboard_guis_get_the_mouse_where_they_are_drawn() {
    let (lua, engine) = start_with(800.0, 600.0, "play", None);
    run(
        &lua,
        &engine,
        r##"
local UIS = game:GetService("UserInputService")
local PlayerGui = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
local Camera = workspace.CurrentCamera
Camera.CameraType = Enum.CameraType.Scriptable
Camera.FieldOfView = 70
Camera.CFrame = CFrame.lookAt(Vector3.new(0, 0, 20), Vector3.zero)
local Log = {}
local function Part(Z)
	local P = Instance.new("Part")
	P.Anchored = true
	P.Size = Vector3.new(4, 1, 2)
	P.Position = Vector3.new(0, 0, Z)
	P.Parent = workspace
	return P
end
local function Billboard(Name, Adornee, ButtonSize)
	local B = Instance.new("BillboardGui")
	B.Name = Name
	B.Adornee = Adornee
	B.Size = UDim2.fromOffset(200, 100)
	B.AlwaysOnTop = true
	B.Active = true
	local Button = Instance.new("TextButton")
	Button.Name = Name .. "Button"
	Button.AutoButtonColor = false
	Button.Position = UDim2.fromScale(1 - ButtonSize, 0)
	Button.Size = UDim2.fromScale(ButtonSize, 1)
	Button.Parent = B
	Button.MouseEnter:Connect(function() table.insert(Log, Button.Name .. ".MouseEnter") end)
	Button.MouseLeave:Connect(function() table.insert(Log, Button.Name .. ".MouseLeave") end)
	Button.Activated:Connect(function() table.insert(Log, Button.Name .. ".Activated") end)
	B.Parent = PlayerGui
	return B, Button
end
UIS.InputBegan:Connect(function(Input, Processed)
	if Input.UserInputType == Enum.UserInputType.MouseButton1 then table.insert(Log, `UIS.InputBegan {Processed}`) end
end)
local BB, Button = Billboard("A", Part(0), 0.5)
local function Frame()
	StepDisplay(1 / 60)
	Flush()
	UpdateAll()
end
local function Move(X, Y)
	Dispatch({ type = "move", x = X, y = Y })
	Frame()
end
local function Click(X, Y)
	Move(X, Y)
	Dispatch({ type = "down", x = X, y = Y, button = 1 })
	Flush()
	Dispatch({ type = "up", x = X, y = Y, button = 1 })
	Flush()
	Frame()
end
local function Taken()
	local Joined = table.concat(Log, ",")
	table.clear(Log)
	return Joined
end
-- (a frame takes where the billboards are once a move asked for hits)
Move(10, 10)
Frame()
-- its button is the right half of its rect: 400-500 across, 250-350 down
Move(450, 300)
local Joined = Taken()
assert(Joined == "AButton.MouseEnter", Joined)
Move(350, 300)
Joined = Taken()
assert(Joined == "AButton.MouseLeave", Joined)
Click(450, 300)
Joined = Taken()
assert(Joined == "AButton.MouseEnter,UIS.InputBegan true,AButton.Activated", Joined)
-- a ScreenGui's Active frame over it keeps the click; an inactive one lets it through
local Screen = Instance.new("ScreenGui")
Screen.IgnoreGuiInset = true
local Cover = Instance.new("Frame")
Cover.Position = UDim2.fromOffset(420, 280)
Cover.Size = UDim2.fromOffset(60, 40)
Cover.Active = true
Cover.Parent = Screen
Screen.Parent = PlayerGui
Move(10, 10)
Taken()
Click(450, 300)
Joined = Taken()
assert(Joined == "UIS.InputBegan true", Joined)
Cover.Active = false
Move(10, 10)
Taken()
Click(450, 300)
Joined = Taken()
assert(Joined == "AButton.MouseEnter,UIS.InputBegan true,AButton.Activated", Joined)
Screen:Destroy()
-- not Active: nothing
Move(10, 10)
Taken()
BB.Active = false
Frame()
Click(450, 300)
Joined = Taken()
assert(Joined == "UIS.InputBegan false", Joined)
BB.Active = true
-- adorned to a part taken out of the Workspace: not drawn, nothing
local AdorneeA = BB.Adornee
AdorneeA.Parent = nil
Move(10, 10)
Frame()
Taken()
Click(450, 300)
Joined = Taken()
assert(Joined == "UIS.InputBegan false", Joined)
AdorneeA.Parent = workspace
-- a nearer billboard that is not AlwaysOnTop, its button the whole rect: below the AlwaysOnTop one, above it once neither is
local Near, NearButton = Billboard("N", Part(10), 1)
Near.AlwaysOnTop = false
Move(10, 10)
Frame()
Taken()
Click(450, 300)
Joined = Taken()
assert(Joined == "AButton.MouseEnter,UIS.InputBegan true,AButton.Activated", Joined)
BB.AlwaysOnTop = false
Move(10, 10)
Frame()
Taken()
Click(450, 300)
Joined = Taken()
assert(Joined == "NButton.MouseEnter,UIS.InputBegan true,NButton.Activated", Joined)
"##,
    );
}

/// The draw order keeps each ScreenGui's part while nothing in it changed (hit.rs `collect_screen`): a move in one ScreenGui and a
/// ZIndex change in another give the order collected anew, and the untouched ScreenGui's part is the one kept
#[test]
fn the_draw_order_keeps_untouched_screen_guis_and_recollects_changed_ones() {
    let (lua, engine) = start(800.0, 600.0);
    run(
        &lua,
        &engine,
        r#"
local PlayerGui = game:GetService("Players").LocalPlayer:WaitForChild("PlayerGui")
local function Screen(Name)
	local Gui = Instance.new("ScreenGui")
	Gui.Name = Name
	for I = 1, 3 do
		local Frame = Instance.new("Frame")
		Frame.Name = "F" .. I
		Frame.Size = UDim2.fromOffset(50, 50)
		Frame.Position = UDim2.fromOffset(I * 60, 10)
		Frame.Parent = Gui
	end
	Gui.Parent = PlayerGui
	return Gui
end
_G.A, _G.B, _G.C = Screen("A"), Screen("B"), Screen("C")
"#,
    );
    let input = super::get(&engine).expect("input");
    let order = |engine: &Rc<Engine>| {
        crate::engine::layout::update_all(engine);
        format!("{:?}", input.draw_order(engine))
    };
    let fresh = |engine: &Rc<Engine>| format!("{:?}", input.screen_order_fresh(engine).0);
    let part_of = |engine: &Rc<Engine>, name: &str| {
        let id = crate::engine::lua::instance::find_first_child(engine, engine.world().game, Some(name.as_bytes()), true).expect("gui");
        input.screen_order_fresh(engine).1.into_iter().find(|&(root, _)| root == id).map(|(_, at)| at)
    };
    assert_eq!(order(&engine), fresh(&engine), "the first order is the order collected anew");
    let c_before = part_of(&engine, "C").expect("C's part");
    run(&lua, &engine, "_G.A.F2.Position = UDim2.fromOffset(300, 200)");
    assert_eq!(order(&engine), fresh(&engine), "after a move in A the order is the order collected anew");
    run(&lua, &engine, "_G.B.F1.ZIndex = 5");
    assert_eq!(order(&engine), fresh(&engine), "after a ZIndex change in B the order is the order collected anew");
    run(&lua, &engine, "local F = Instance.new('Frame') F.Size = UDim2.fromOffset(20, 20) F.Parent = _G.A");
    assert_eq!(order(&engine), fresh(&engine), "after a frame added to A the order is the order collected anew");
    assert_eq!(part_of(&engine, "C"), Some(c_before), "C, untouched, keeps its part");
}
