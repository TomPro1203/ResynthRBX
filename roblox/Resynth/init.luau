--!strict
local Format = require(script:WaitForChild("Format"))
local Player = require(script:WaitForChild("Player"))

export type Song = Format.Song
export type Options = Player.Options
export type Handle = Player.Handle

local Resynth = {}

Resynth.Decode = Format.Decode

function Resynth.Play(Source: Instance | string | Song, Options: Options?): Handle
	local Song = if typeof(Source) == "table" then Source :: Song else Format.Decode(Source :: Instance | string)
	return Player.Play(Song, Options)
end

return Resynth
