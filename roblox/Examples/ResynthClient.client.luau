--!strict
local ReplicatedStorage = game:GetService("ReplicatedStorage")

local Resynth = require(ReplicatedStorage:WaitForChild("Resynth"))
local AudioFolder = ReplicatedStorage:WaitForChild("Audio")

local MasterGain = script:GetAttribute("MasterGain")
local Playlist = script:GetAttribute("Playlist")
local GapSeconds = 3
local Order: { string } = {}

if typeof(Playlist) == "string" and Playlist ~= "" then
	for Name in string.gmatch(Playlist, "[^,%s]+") do
		table.insert(Order, Name)
	end
else
	for _, Child in AudioFolder:GetChildren() do
		table.insert(Order, Child.Name)
	end
	table.sort(Order)
end

for _, Name in Order do
	local Source = AudioFolder:FindFirstChild(Name)
	if not Source then
		continue
	end
	task.wait(GapSeconds)
	local Handle = Resynth.Play(Source, { MasterGain = if typeof(MasterGain) == "number" then MasterGain else 1 })
	while Handle.Playing do
		task.wait(0.5)
	end
end
