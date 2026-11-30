-- A UIDragDetector's points in its ScreenGui's space, under Roblox's top bar: a button at offset (300, 200) with a detector,
-- in a ScreenGui that keeps the bar's inset (dragged from 0.2 s), then in one that ignores it (from 0.7 s). Prints its
-- DragStart and DragEnd, its InputBegan's Position and its AbsolutePosition. native/tests/drag_detector.rs drives it.
return function()
	local Players = game:GetService("Players")
	local function make(ignore: boolean)
		local name = if ignore then "ignoring" else "keeping"
		local root = Instance.new("ScreenGui")
		root.Name = name
		root.IgnoreGuiInset = ignore
		local button = Instance.new("TextButton")
		button.Position = UDim2.fromOffset(300, 200)
		button.Size = UDim2.fromOffset(120, 120)
		button.Parent = root
		local detector = Instance.new("UIDragDetector")
		detector.ResponseStyle = Enum.UIDragDetectorResponseStyle.CustomOffset
		detector.Parent = button
		detector.DragStart:Connect(function(at) print(`{name} DragStart {at.X},{at.Y}`) end)
		detector.DragEnd:Connect(function(at)
			print(`{name} DragEnd {at.X},{at.Y}`)
			print(`{name} AbsolutePosition {button.AbsolutePosition.X},{button.AbsolutePosition.Y}`)
		end)
		button.InputBegan:Connect(function(input) print(`{name} InputBegan {input.Position.X},{input.Position.Y}`) end)
		root.Parent = Players.LocalPlayer:WaitForChild("PlayerGui")
		return root
	end
	local keeping = make(false)
	task.delay(0.5, function()
		keeping:Destroy()
		make(true)
	end)
end
