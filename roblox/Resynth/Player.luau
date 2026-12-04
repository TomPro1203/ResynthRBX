--!strict
local SoundService = game:GetService("SoundService")
local RunService = game:GetService("RunService")
local UserInputService = game:GetService("UserInputService")
local Format = require(script.Parent:WaitForChild("Format"))

export type Song = Format.Song

export type Options = {
	MasterGain: number?,
	Loop: boolean?,
	StartDelay: number?,
	StartAt: number?,
	MaxOsc: number?,
}

export type Handle = {
	Song: Song,
	Playing: boolean,
	StartTime: number,
	Stop: (Handle) -> (),
}

type Voice = {
	Player: AudioPlayer,
	Fader: AudioFader,
	FaderR: AudioFader?,
	Base: number,
	Gain: number,
	Level: number,
}

type Pair = {
	Voices: { Voice },
	Current: number,
	PanL: number,
	PanR: number,
}

type NoiseBand = {
	Fader: AudioFader,
	FaderR: AudioFader?,
	Level: number,
	PanL: number,
	PanR: number,
}

local Player = {}

local DbFloor = -72
local DeepDbFloor = -96
local NoiseLo = 200
local NoiseHi = 16000
local NoiseK = 8
local NoiseQScale = 0.5
local NoiseSources = 3
local MinSpeed = 0.01
local MaxSpeed = 20
local BufferSeconds = 1024 / 48000
local FadeFrames = 5
local PanSteps = 20

Player.Decode = Format.Decode

local function BuildGains(Floor: number): { number }
	local Gains: { number } = table.create(256, 0)
	for Vol = 1, 255 do
		Gains[Vol + 1] = 10 ^ ((Floor + (Vol - 1) / 254 * -Floor) / 20)
	end
	return Gains
end

local DbGains = BuildGains(DbFloor)
local DeepDbGains = BuildGains(DeepDbFloor)

function Player.VolToGain(Vol: number, VolDb: boolean, DeepFloor: boolean?): number
	if not VolDb then
		return Vol / 255
	end
	return if DeepFloor then DeepDbGains[Vol + 1] else DbGains[Vol + 1]
end

local TemplateFolder = script.Parent:WaitForChild("Templates") :: Folder
local Config = require(script.Parent:WaitForChild("Config"))

assert(Config.SineAsset ~= "" and Config.NoiseAsset ~= "", "Set SineAsset and NoiseAsset in Config")

do
	local Sine = TemplateFolder:WaitForChild("Sine") :: AudioPlayer
	local Noise = TemplateFolder:WaitForChild("Noise") :: AudioPlayer
	Sine.Asset = Config.SineAsset
	Sine:SetAttribute("Gain", Config.SineGain)
	Noise.Asset = Config.NoiseAsset
	Noise:SetAttribute("Gain", Config.NoiseGain)
end
local OutputFolder = SoundService:FindFirstChild("ResynthOutput") :: Folder?

local function GetFolders(): (Folder, Folder)
	if not OutputFolder then
		local Copy = (script.Parent:WaitForChild("Output") :: Folder):Clone()
		Copy.Name = "ResynthOutput"
		Copy.Parent = SoundService
		OutputFolder = Copy
	end
	return TemplateFolder, OutputFolder :: Folder
end

local function SineTemplates(Templates: Folder): { AudioPlayer }
	local List: { AudioPlayer } = {}
	for _, Child in Templates:GetChildren() do
		if Child:IsA("AudioPlayer") and typeof(Child:GetAttribute("BaseFreq")) == "number" then
			table.insert(List, Child)
		end
	end
	assert(#List > 0, "No sine template found")
	return List
end

local function PickTemplate(List: { AudioPlayer }, Freq: number): (AudioPlayer, number)
	local Best, BestBase, BestScore = List[1], List[1]:GetAttribute("BaseFreq") :: number, math.huge
	for _, Template in List do
		local Base = Template:GetAttribute("BaseFreq") :: number
		local Ratio = Freq / Base
		local Penalty = if Ratio < MinSpeed or Ratio > MaxSpeed then 100 else 0
		local Score = math.abs(math.log(Ratio, 2)) + Penalty
		if Score < BestScore then
			Best, BestBase, BestScore = Template, Base, Score
		end
	end
	return Best, BestBase
end

function Player.Wire(Templates: Folder, Parent: Instance, Source: Instance, Target: Instance): Wire
	local NewWire = (Templates:WaitForChild("Wire") :: Wire):Clone()
	NewWire.SourceInstance = Source
	NewWire.TargetInstance = Target
	NewWire.Parent = Parent
	return NewWire
end

function Player.StereoReady(): boolean
	local _, Output = GetFolders()
	return Output:FindFirstChild("MixL") ~= nil and Output:FindFirstChild("MixR") ~= nil
end

function Player.PanGains(Pan: number): (number, number)
	local P = math.clamp(Pan / PanSteps, 0, 1)
	return 2 * (1 - P), 2 * P
end

local function Attach(Templates: Folder, Output: Instance, Parent: Instance, Source: Instance, Stereo: boolean): (AudioFader, AudioFader?)
	local Fader = (Templates:WaitForChild("Fader") :: AudioFader):Clone()
	Fader.Volume = 0
	Fader.Parent = Parent
	Player.Wire(Templates, Parent, Source, Fader)
	if not Stereo then
		Player.Wire(Templates, Parent, Fader, Output:WaitForChild("Mix"))
		return Fader, nil
	end
	local FaderR = (Templates:WaitForChild("Fader") :: AudioFader):Clone()
	FaderR.Volume = 0
	FaderR.Parent = Parent
	Player.Wire(Templates, Parent, Source, FaderR)
	Player.Wire(Templates, Parent, Fader, Output:WaitForChild("MixL"))
	Player.Wire(Templates, Parent, FaderR, Output:WaitForChild("MixR"))
	return Fader, FaderR
end

function Player.BuildVoice(Freq: number, Parent: Instance?, Stereo: boolean?): Voice
	local Templates, Output = GetFolders()
	local Voices = Parent or Output:WaitForChild("Voices")
	local Template, Base = PickTemplate(SineTemplates(Templates), Freq)
	local Source = Template:Clone()
	Source.Looping = true
	Source.PlaybackSpeed = math.clamp(Freq / Base, MinSpeed, MaxSpeed)
	Source.Parent = Voices
	local Fader, FaderR = Attach(Templates, Output, Voices, Source, Stereo == true)
	local Gain = Template:GetAttribute("Gain")
	return { Player = Source, Fader = Fader, FaderR = FaderR, Base = Base, Gain = if typeof(Gain) == "number" then Gain else 1, Level = 0 }
end

function Player.NoiseBand(Band: number, NumBands: number): (number, number)
	local Ratio = (NoiseHi / NoiseLo) ^ (1 / NumBands)
	local Lo = NoiseLo * Ratio ^ (Band - 1)
	local Hi = Lo * Ratio
	local Centre = math.sqrt(Lo * Hi)
	return Centre, Centre / (Hi - Lo) * NoiseQScale
end

function Player.BuildNoise(NumBands: number, Parent: Instance, Used: { [number]: boolean }?, Stereo: boolean?): { [number]: NoiseBand }
	local Templates, Output = GetFolders()
	local NoiseTemplate = Templates:FindFirstChild("Noise") :: AudioPlayer?
	local FilterTemplate = Templates:FindFirstChild("BandFilter") :: AudioFilter?
	if not NoiseTemplate or not FilterTemplate then
		warn("Resynth: noise template missing, playing without noise")
		return {}
	end
	local ClipLength = if NoiseTemplate.TimeLength > 0 then NoiseTemplate.TimeLength else 4
	local Faders: { [number]: NoiseBand } = {}
	local Sources: { AudioPlayer } = {}
	for Band = 1, NumBands do
		if Used and not Used[Band] then
			continue
		end
		local Slot = Band % NoiseSources + 1
		local Source = Sources[Slot]
		if not Source then
			Source = NoiseTemplate:Clone()
			Source.Looping = true
			Source.TimePosition = (Slot * 0.9) % (ClipLength - 0.05)
			Source.Parent = Parent
			Sources[Slot] = Source
		end
		local Centre, Q = Player.NoiseBand(Band, NumBands)
		local First = FilterTemplate:Clone()
		local Second = FilterTemplate:Clone()
		for _, Filter in { First, Second } do
			Filter.FilterType = Enum.AudioFilterType.Bandpass
			Filter.Frequency = Centre
			Filter.Q = Q
			Filter.Parent = Parent
		end
		Player.Wire(Templates, Parent, Source, First)
		Player.Wire(Templates, Parent, First, Second)
		local Fader, FaderR = Attach(Templates, Output, Parent, Second, Stereo == true)
		Faders[Band] = { Fader = Fader, FaderR = FaderR, Level = 0, PanL = 1, PanR = 1 }
	end
	return Faders
end

function Player.DefaultMaxOsc(): number
	if UserInputService.TouchEnabled and not UserInputService.KeyboardEnabled then
		return 180
	end
	if UserInputService.GamepadEnabled and not UserInputService.KeyboardEnabled then
		return 230
	end
	return math.huge
end

function Player.Play(Song: Song, Options: Options?): Handle
	local Opts: Options = Options or {}
	local MasterGain = Opts.MasterGain or Config.MasterGain
	local StartDelay = Opts.StartDelay or 0.25
	local MaxOsc = Opts.MaxOsc or Player.DefaultMaxOsc()
	local _, Output = GetFolders()
	local Voices: Instance = Output:WaitForChild("Voices")
	local UsedOsc: { [number]: boolean } = {}
	local UsedBand: { [number]: boolean } = {}
	for _, Ops in Song.Frames do
		for K = 1, #Ops, 3 do
			if Ops[K + 2] > 0 then
				UsedOsc[Ops[K]] = true
			end
		end
	end
	for _, Ops in Song.NoiseFrames do
		for K = 1, #Ops, 2 do
			if Ops[K + 1] > 0 then
				UsedBand[Ops[K]] = true
			end
		end
	end
	local Stereo = Song.Stereo and Player.StereoReady()
	local Mixes: { AudioFader } = { Output:WaitForChild("Mix") :: AudioFader }
	if Stereo then
		table.insert(Mixes, Output:WaitForChild("MixL") :: AudioFader)
		table.insert(Mixes, Output:WaitForChild("MixR") :: AudioFader)
	end
	for _, Mix in Mixes do
		Mix.Volume = 0
	end
	Voices:ClearAllChildren()

	local PairList: { Pair } = {}
	local CentState = table.clone(Song.InitCents)
	local VoiceCount = if Song.HasOnsets then 2 else 1
	for Osc = 1, Song.NumOsc do
		local Freq = math.max(CentState[Osc] / 100, 1)
		local PairVoices: { Voice } = {}
		for _ = 1, VoiceCount do
			table.insert(PairVoices, Player.BuildVoice(Freq, Voices, Stereo))
		end
		PairList[Osc] = { Voices = PairVoices, Current = 1, PanL = 1, PanR = 1 }
		Format.Breathe()
	end

	local NoiseFaders: { [number]: NoiseBand } = if Song.NumNoise > 0 then Player.BuildNoise(Song.NumNoise, Voices, UsedBand, Stereo) else {}
	local NoiseGain = 1
	do
		local Templates = GetFolders()
		local NoiseTemplate = Templates:FindFirstChild("Noise")
		local Gain = if NoiseTemplate then NoiseTemplate:GetAttribute("Gain") else nil
		if typeof(Gain) == "number" then
			NoiseGain = Gain
		end
	end

	local Scale = Song.GlobalNorm * MasterGain
	local StartTime = Opts.StartAt or SoundService:GetMixerTime() + math.ceil(StartDelay / BufferSeconds) * BufferSeconds
	for Index, Pair in PairList do
		if not UsedOsc[Index] or Index > MaxOsc then
			continue
		end
		local Voice = Pair.Voices[1]
		local At = StartTime - (1 + Index % 8) * BufferSeconds
		Voice.Player.TimePosition = ((Song.InitPhases[Index] or 0) / Voice.Base - Voice.Player.PlaybackSpeed * (StartTime - At)) % (1 / Voice.Base)
		Voice.Player:Play(At)
	end

	local function SetLevel(Voice: Voice, Pair: Pair, Level: number)
		Voice.Level = Level
		Voice.Fader.Volume = math.clamp(Level * Pair.PanL, 0, 10)
		local FaderR = Voice.FaderR
		if FaderR then
			FaderR.Volume = math.clamp(Level * Pair.PanR, 0, 10)
		end
	end

	local function SetNoise(Band: NoiseBand, Level: number)
		Band.Level = Level
		Band.Fader.Volume = math.clamp(Level * Band.PanL, 0, 10)
		local FaderR = Band.FaderR
		if FaderR then
			FaderR.Volume = math.clamp(Level * Band.PanR, 0, 10)
		end
	end

	local function ApplyPans(FrameIndex: number)
		local Ops = Song.PanFrames[FrameIndex]
		if Ops then
			for K = 1, #Ops, 2 do
				local Pair = PairList[Ops[K]]
				if Pair then
					Pair.PanL, Pair.PanR = Player.PanGains(Ops[K + 1])
					local Voice = Pair.Voices[Pair.Current]
					SetLevel(Voice, Pair, Voice.Level)
				end
			end
		end
		local NoiseOps = Song.NoisePanFrames[FrameIndex]
		if NoiseOps then
			for K = 1, #NoiseOps, 2 do
				local Band = NoiseFaders[NoiseOps[K]]
				if Band then
					Band.PanL, Band.PanR = Player.PanGains(NoiseOps[K + 1])
					SetNoise(Band, Band.Level)
				end
			end
		end
	end

	local StopQueue: { [Voice]: boolean } = {}
	local StopNow: { Voice } = {}

	local function FlushStops()
		table.clear(StopNow)
		for Voice in StopQueue do
			table.insert(StopNow, Voice)
		end
		table.clear(StopQueue)
		for _, Voice in StopNow do
			Voice.Player:Stop()
		end
	end

	local function ScheduleOnsets(FrameIndex: number)
		local List = Song.Onsets[FrameIndex]
		if not List then
			return
		end
		local FrameStart = StartTime + (FrameIndex - 1) / Song.Fps
		local Ops = Song.Frames[FrameIndex]
		local NextCents: { [number]: number } = {}
		if Ops then
			for K = 1, #Ops, 3 do
				NextCents[Ops[K]] = Ops[K + 1]
			end
		end
		for K = 1, #List, 3 do
			local Osc = List[K]
			local Pair = PairList[Osc]
			if Pair and #Pair.Voices > 1 and Osc <= MaxOsc then
				local Old = Pair.Voices[Pair.Current]
				local New = Pair.Voices[3 - Pair.Current]
				local At = FrameStart + List[K + 1]
				New.Player.PlaybackSpeed = math.clamp((NextCents[Osc] or CentState[Osc]) / 100 / New.Base, MinSpeed, MaxSpeed)
				New.Player.TimePosition = List[K + 2] / New.Base
				SetLevel(New, Pair, Old.Level)
				StopQueue[New] = nil
				New.Player:Play(At)
			end
		end
	end

	local function SwitchOnsets(FrameIndex: number)
		local List = Song.Onsets[FrameIndex]
		if not List then
			return
		end
		for K = 1, #List, 3 do
			local Pair = PairList[List[K]]
			if Pair and #Pair.Voices > 1 then
				local Old = Pair.Voices[Pair.Current]
				SetLevel(Old, Pair, 0)
				StopQueue[Old] = true
				Pair.Current = 3 - Pair.Current
			end
		end
	end

	local function ApplyFrame(FrameIndex: number)
		FlushStops()
		if FrameIndex <= FadeFrames then
			for _, Mix in Mixes do
				Mix.Volume = FrameIndex / FadeFrames
			end
		end
		SwitchOnsets(FrameIndex)
		if Stereo then
			ApplyPans(FrameIndex)
		end
		local Ops = Song.Frames[FrameIndex]
		if Ops then
			for K = 1, #Ops, 3 do
				local Osc, Cents, Vol = Ops[K], Ops[K + 1], Ops[K + 2]
				local Pair = PairList[Osc]
				local Voice = Pair.Voices[Pair.Current]
				if Cents ~= CentState[Osc] then
					CentState[Osc] = Cents
					Voice.Player.PlaybackSpeed = math.clamp(Cents / 100 / Voice.Base, MinSpeed, MaxSpeed)
				end
				SetLevel(Voice, Pair, Player.VolToGain(Vol, Song.VolDb, Song.DeepFloor) * Scale * Voice.Gain)
			end
		end
		local NoiseOps = Song.NoiseFrames[FrameIndex]
		if NoiseOps and next(NoiseFaders) ~= nil then
			for K = 1, #NoiseOps, 2 do
				local Band = NoiseFaders[NoiseOps[K]]
				if Band then
					SetNoise(Band, Player.VolToGain(NoiseOps[K + 1], Song.VolDb, Song.DeepFloor) * Scale * NoiseK * NoiseGain)
				end
			end
		end
		ScheduleOnsets(FrameIndex + 1)
	end

	for _, Child in Voices:GetChildren() do
		if Child:IsA("AudioPlayer") and Child.Name == "Noise" then
			Child:Play(StartTime)
		end
	end
	ScheduleOnsets(1)

	local Handle: Handle
	local CurrentFrame = 0
	local LastClock = os.clock()
	local LastMix = -1
	local DtEma = 1 / 60
	local Connection: RBXScriptConnection

	local function Stop(_: Handle)
		if not Handle.Playing then
			return
		end
		Handle.Playing = false
		Connection:Disconnect()
		Voices:ClearAllChildren()
	end

	Handle = { Song = Song, Playing = true, StartTime = StartTime, Stop = Stop }

	Connection = RunService.PreRender:Connect(function()
		local Now = os.clock()
		local Dt = Now - LastClock
		LastClock = Now

		local Mix = SoundService:GetMixerTime()
		local Fresh = Mix ~= LastMix
		LastMix = Mix
		local Current = math.floor((Mix - StartTime + 1e-4) * Song.Fps) + 1
		if Current > Song.NumFrames then
			if Opts.Loop then
				Stop(Handle)
				task.defer(Player.Play, Song, Options)
			else
				Stop(Handle)
			end
			return
		end
		DtEma += (math.min(Dt, 0.1) - DtEma) * 0.1
		local Defer = Fresh and Dt + DtEma < BufferSeconds - 0.002
		local Wanted = math.min(if Defer then Current - 1 else Current, Song.NumFrames)
		while CurrentFrame < Wanted do
			CurrentFrame += 1
			ApplyFrame(CurrentFrame)
		end
	end)

	return Handle
end

return Player
