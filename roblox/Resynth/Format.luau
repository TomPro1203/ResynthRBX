--!strict
--!native

local Format = {}

local FrameBudget = 0.003
local LastYield = os.clock()

local function Breathe()
	if os.clock() - LastYield > FrameBudget then
		task.wait()
		LastYield = os.clock()
	end
end

function Format.Breathe()
	Breathe()
end

export type Song = {
	Fps: number,
	NumFrames: number,
	NumOsc: number,
	GlobalNorm: number,
	VolDb: boolean,
	DeepFloor: boolean,
	InitCents: { number },
	InitPhases: { number },
	Frames: { [number]: { number } },
	Onsets: { [number]: { number } },
	HasOnsets: boolean,
	NumNoise: number,
	NoiseFrames: { [number]: { number } },
	Stereo: boolean,
	PanFrames: { [number]: { number } },
	NoisePanFrames: { [number]: { number } },
}



local B64Lookup: { [number]: number } = {}
do
	local Chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
	for Index = 1, #Chars do
		B64Lookup[string.byte(Chars, Index)] = Index - 1
	end
end

local B85Lookup: { [number]: number } = {}
do
	local Chars = "!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\^_`abcdefghijklmnopqrstuv"
	for Index = 1, #Chars do
		B85Lookup[string.byte(Chars, Index)] = Index - 1
	end
end

function Format.DecodeBase85(Text: string): buffer
	local Function = function(Index: number): number
		local A, B, C, D, E = string.byte(Text, Index, Index + 4)
		return (((B85Lookup[A] * 85 + B85Lookup[B]) * 85 + B85Lookup[C]) * 85 + B85Lookup[D]) * 85 + B85Lookup[E]
	end
	local Length = Function(2)
	local Out = buffer.create(Length + 12)
	local Pos = 0
	for Index = 7, #Text - 4, 5 do
		buffer.writeu32(Out, Pos, bit32.byteswap(Function(Index)))
		Pos += 4
		if Pos % 4096 == 0 then
			Breathe()
		end
	end
	return Out
end

local function CollectText(Source: Instance | string | { string }): string
	if typeof(Source) == "string" then
		return Source
	end
	if typeof(Source) == "table" then
		return table.concat(Source)
	end
	if Source:IsA("ModuleScript") then
		return CollectText((require :: any)(Source))
	end
	local Modules: { ModuleScript } = {}
	for _, Child in Source:GetChildren() do
		if Child:IsA("ModuleScript") then
			table.insert(Modules, Child)
		end
	end
	table.sort(Modules, function(A, B)
		local NumA = tonumber(string.match(A.Name, "%d+$")) or 0
		local NumB = tonumber(string.match(B.Name, "%d+$")) or 0
		return NumA < NumB
	end)
	local Parts: { string } = {}
	for _, Module in Modules do
		table.insert(Parts, CollectText(Module))
	end
	return table.concat(Parts)
end

function Format.DecodeBase64(Text: string): buffer
	local Clean = (string.gsub(Text, "[^%w%+/=]", ""))
	local Pad = #(string.match(Clean, "=*$") or "")
	local OutLen = (#Clean // 4) * 3 - Pad
	local Out = buffer.create(math.max(OutLen, 0))
	local Pos = 0
	for Index = 1, #Clean, 4 do
		local B1, B2, B3, B4 = string.byte(Clean, Index, Index + 3)
		local N = (B64Lookup[B1] or 0) * 262144 + (B64Lookup[B2 or 0] or 0) * 4096 + (B64Lookup[B3 or 0] or 0) * 64 + (B64Lookup[B4 or 0] or 0)
		if Pos < OutLen then buffer.writeu8(Out, Pos, bit32.rshift(N, 16)) end
		if Pos + 1 < OutLen then buffer.writeu8(Out, Pos + 1, bit32.band(bit32.rshift(N, 8), 255)) end
		if Pos + 2 < OutLen then buffer.writeu8(Out, Pos + 2, bit32.band(N, 255)) end
		Pos += 3
		if Index % 400000 == 1 then
			task.wait()
		end
	end
	return Out
end

function Format.Decode(Source: Instance | string | { string }): Song
	local Text = CollectText(Source)
	local Bytes = if string.sub(Text, 1, 1) == "~" then Format.DecodeBase85(Text) else Format.DecodeBase64(Text)
	local Size = buffer.len(Bytes)
	assert(Size >= 4 and buffer.readstring(Bytes, 0, 4) == "RSYN", "Not a Resynth file")

	local Cur = 4
	local function U8(): number
		assert(Cur < Size, "File is cut off")
		local Value = buffer.readu8(Bytes, Cur)
		Cur += 1
		return Value
	end
	local function U16(): number
		local Value = buffer.readu16(Bytes, Cur)
		Cur += 2
		return Value
	end
	local function U32(): number
		local Value = buffer.readu32(Bytes, Cur)
		Cur += 4
		return Value
	end
	local function F32(): number
		local Value = buffer.readf32(Bytes, Cur)
		Cur += 4
		return Value
	end
	local function Var(): number
		local Value, Shift = 0, 0
		while true do
			local Byte = U8()
			Value += bit32.lshift(bit32.band(Byte, 127), Shift)
			if Byte < 128 then
				return Value
			end
			Shift += 7
		end
	end

	local Version = U8()
	local Flags = U8()
	local FreqUnit = if Version >= 4 and bit32.band(Flags, 8) ~= 0 then 5 else 1
	assert(Version >= 2 and Version <= 4, "Unknown file version " .. Version)
	local Fps = F32()
	local NumFrames = U32()
	local NumOsc = U16()
	local NumNoise = U8()
	local GlobalNorm = F32()
	F32()
	U16()

	local InitCents = table.create(NumOsc, 0)
	for Osc = 1, NumOsc do
		InitCents[Osc] = Var() * FreqUnit
	end
	local InitPhases = table.create(NumOsc, 0)
	if Version >= 3 then
		for Osc = 1, NumOsc do
			InitPhases[Osc] = U16() / 65535
		end
	end
	local NumPackets = U32()

	local CentState = table.clone(InitCents)
	local Frames: { [number]: { number } } = {}
	local Onsets: { [number]: { number } } = {}
	local NoiseFrames: { [number]: { number } } = {}
	local PanFrames: { [number]: { number } } = {}
	local NoisePanFrames: { [number]: { number } } = {}
	local FrameIndex = 0

	local function ReadPans(Into: { [number]: { number } }, Limit: number)
		local Count = Var()
		local Ops = table.create(Count * 2, 0)
		local Index0 = -1
		local K = 1
		for _ = 1, Count do
			Index0 += Var() + 1
			local Pan = U8()
			if Index0 + 1 <= Limit then
				Ops[K], Ops[K + 1] = Index0 + 1, Pan
				K += 2
			end
		end
		Into[FrameIndex] = Ops
	end

	if Version >= 4 then
		local CtxCents, CtxVol, CtxSkipN, CtxSkipGap, CtxNoiseN, CtxNoiseGap, CtxNoiseVol, CtxOnsetN, CtxOnsetGap, CtxOnsetOff, CtxPanN, CtxPanGap = 0, 132, 708, 709, 710, 711, 712, 720, 721, 722, 723, 725
		local NumCtx = 727
		local CtxS = table.create(NumCtx, 4)
		local CtxN = table.create(NumCtx, 1)
		local Units = table.create(NumOsc, 0)
		for Osc = 1, NumOsc do
			Units[Osc] = InitCents[Osc] // FreqUnit
		end
		local VolState = table.create(NumOsc, 0)
		local LastD = table.create(NumOsc, 0)
		local LastDv = table.create(NumOsc, 0)
		local NoiseState = table.create(math.max(NumNoise, 1), 0)
		local Skipped = table.create(NumOsc, false)
		local Bit = 0
		local function Bits(Count: number): number
			if Count == 0 then
				return 0
			end
			local Value = buffer.readbits(Bytes, Bit, Count)
			Bit += Count
			return Value
		end
		local function Rice(C: number): number
			local S, N = CtxS[C + 1], CtxN[C + 1]
			local T = (S + N - 1) // N
			local K = if T <= 1 then 0 else 32 - bit32.countlz(T - 1)
			local Peek = buffer.readbits(Bytes, Bit, 25)
			local Q = bit32.countrz(bit32.bnot(Peek))
			local U: number
			if Q >= 24 then
				Bit += 24
				U = Bits(32)
			else
				Bit += Q + 1
				U = Q * 2 ^ K + Bits(K)
			end
			S += math.min(U, 1048576)
			N += 1
			if N >= 64 then
				S //= 2
				N //= 2
			end
			CtxS[C + 1], CtxN[C + 1] = S, N
			return U
		end
		local function Signed(U: number): number
			return if U % 2 == 0 then U // 2 else -((U + 1) // 2)
		end
		local function BitLen(X: number): number
			return if X <= 0 then 0 else 32 - bit32.countlz(X)
		end
		local function Octave(Unit: number): number
			return math.min(BitLen(Unit // (2000 // FreqUnit)), 10)
		end
		local function ReadPansV4(Side: number, Into: { [number]: { number } }, Limit: number)
			local Count = Rice(CtxPanN + Side)
			local Ops = table.create(Count * 2, 0)
			local Index0 = -1
			local K = 1
			for _ = 1, Count do
				Index0 += Rice(CtxPanGap + Side) + 1
				local Pan = Bits(5)
				if Index0 + 1 <= Limit then
					Ops[K], Ops[K + 1] = Index0 + 1, Pan
					K += 2
				end
			end
			Into[FrameIndex] = Ops
		end
		for Packet = 1, NumPackets do
			local PacketFrames = U16()
			local PacketLen = U32()
			Bit = Cur * 8
			for _ = 1, PacketFrames do
				if FrameIndex >= NumFrames then
					break
				end
				FrameIndex += 1
				Breathe()
				local Has = Bits(6)
				if bit32.band(Has, 1) ~= 0 then
					table.clear(Skipped)
					local Skip = Rice(CtxSkipN)
					local Osc0 = -1
					for _ = 1, Skip do
						Osc0 += Rice(CtxSkipGap) + 1
						Skipped[Osc0 + 1] = true
					end
					local Ops = table.create((NumOsc - Skip) * 3, 0)
					local K = 1
					for Osc = 1, NumOsc do
						if Skipped[Osc] then
							continue
						end
						local Unit, Vol = Units[Osc], VolState[Osc]
						local Oct = Octave(Unit)
						local CC = CtxCents + Oct * 12 + math.min(BitLen(math.abs(LastD[Osc])) // 3, 5) * 2 + (if Vol == 0 then 1 else 0)
						local D = Signed(Rice(CC))
						local CV = CtxVol + bit32.rshift(Vol, 4) * 36 + math.min(BitLen(math.abs(LastDv[Osc])) // 2, 5) * 6 + math.min(Oct // 2, 5)
						local Dv = Signed(Rice(CV))
						LastD[Osc], LastDv[Osc] = D, Dv
						Unit += D
						Vol = math.clamp(Vol + Dv, 0, 255)
						Units[Osc], VolState[Osc] = Unit, Vol
						Ops[K], Ops[K + 1], Ops[K + 2] = Osc, Unit * FreqUnit, Vol
						K += 3
					end
					Frames[FrameIndex] = Ops
				end
				if bit32.band(Has, 2) ~= 0 then
					local Count = Rice(CtxNoiseN)
					local Ops = table.create(Count * 2, 0)
					local Band0 = -1
					local K = 1
					for _ = 1, Count do
						Band0 += Rice(CtxNoiseGap) + 1
						local Base = NoiseState[Band0 + 1] or 0
						local Vol = math.clamp(Base + Signed(Rice(CtxNoiseVol + bit32.rshift(Base, 5))), 0, 255)
						if Band0 + 1 <= NumNoise then
							NoiseState[Band0 + 1] = Vol
							Ops[K], Ops[K + 1] = Band0 + 1, Vol
							K += 2
						end
					end
					NoiseFrames[FrameIndex] = Ops
				end
				if bit32.band(Has, 4) ~= 0 then
					Bits(8)
				end
				if bit32.band(Has, 8) ~= 0 then
					local Count = Rice(CtxOnsetN)
					local List = table.create(Count * 3, 0)
					local Bin0 = -1
					for Index = 1, Count do
						Bin0 += Rice(CtxOnsetGap) + 1
						local Offset = Rice(CtxOnsetOff)
						local Phase = Bits(8)
						local Slot = (Index - 1) * 3
						List[Slot + 1], List[Slot + 2], List[Slot + 3] = Bin0 + 1, Offset / 48000, Phase / 256
					end
					Onsets[FrameIndex] = List
				end
				if bit32.band(Has, 16) ~= 0 then
					ReadPansV4(0, PanFrames, NumOsc)
				end
				if bit32.band(Has, 32) ~= 0 then
					ReadPansV4(1, NoisePanFrames, NumNoise)
				end
			end
			Cur += PacketLen
			if Packet % 8 == 0 then
				task.wait()
			end
		end
		NumPackets = 0
	end

	for Packet = 1, NumPackets do
		local PacketFrames = U16()
		local PacketLen = U32()
		local PacketEnd = Cur + PacketLen
		local Target = math.min(NumFrames, FrameIndex + PacketFrames)
		while Cur < PacketEnd and FrameIndex < Target do
			local Tag = U8()
			if Tag == 0 then
				FrameIndex = math.min(Target, FrameIndex + Var())
			else
				FrameIndex += 1
				if bit32.band(Tag, 1) ~= 0 then
					local Count = Var()
					local Ops = table.create(Count * 3, 0)
					local Osc0 = -1
					local K = 1
					for _ = 1, Count do
						Osc0 += Var() + 1
						local Delta = Var()
						local Vol = U8()
						local Osc = Osc0 + 1
						if Osc >= 1 and Osc <= NumOsc then
							CentState[Osc] += if Delta % 2 == 0 then Delta // 2 else -(Delta + 1) // 2
							Ops[K], Ops[K + 1], Ops[K + 2] = Osc, CentState[Osc], Vol
							K += 3
						end
					end
					Frames[FrameIndex] = Ops
				end
				if bit32.band(Tag, 2) ~= 0 then
					local Count = Var()
					local Ops = table.create(Count * 2, 0)
					local Band0 = -1
					local K = 1
					for _ = 1, Count do
						Band0 += Var() + 1
						local Vol = U8()
						if Band0 + 1 <= NumNoise then
							Ops[K], Ops[K + 1] = Band0 + 1, Vol
							K += 2
						end
					end
					NoiseFrames[FrameIndex] = Ops
				end
				if bit32.band(Tag, 4) ~= 0 then
					U8()
				end
				if bit32.band(Tag, 8) ~= 0 then
					local Count = Var()
					local List = table.create(Count * 3, 0)
					local Bin0 = -1
					for Index = 1, Count do
						Bin0 += Var() + 1
						local Offset = Var()
						local Phase = U8()
						local Slot = (Index - 1) * 3
						List[Slot + 1], List[Slot + 2], List[Slot + 3] = Bin0 + 1, Offset / 48000, Phase / 256
					end
					Onsets[FrameIndex] = List
				end
				if bit32.band(Tag, 16) ~= 0 then
					ReadPans(PanFrames, NumOsc)
				end
				if bit32.band(Tag, 32) ~= 0 then
					ReadPans(NoisePanFrames, NumNoise)
				end
			end
		end
		Cur = PacketEnd
		if Packet % 64 == 0 then
			task.wait()
		end
	end

	return {
		Fps = Fps,
		NumFrames = NumFrames,
		NumOsc = NumOsc,
		GlobalNorm = GlobalNorm,
		VolDb = bit32.band(Flags, 1) ~= 0,
		DeepFloor = bit32.band(Flags, 4) ~= 0,
		InitCents = InitCents,
		InitPhases = InitPhases,
		Frames = Frames,
		Onsets = Onsets,
		HasOnsets = next(Onsets) ~= nil,
		NumNoise = NumNoise,
		NoiseFrames = NoiseFrames,
		Stereo = bit32.band(Flags, 2) ~= 0,
		PanFrames = PanFrames,
		NoisePanFrames = NoisePanFrames,
	}
end

return Format
