# Resynth

Play any audio in Roblox without uploading it.

The converter turns an audio file into a text file. The Resynth module plays that file back in Roblox by layering hundreds of sine waves and some filtered noise.

## Using it

```lua
local Resynth = require(game.ReplicatedStorage.Resynth)

Resynth.Play(game.ReplicatedStorage.Audio.MySong)
```

### Resynth.Play(Source, Options?)

Plays audio and returns a handle.

`Source` can be the inserted file, its text, or something from `Resynth.Decode`.

| Option | Default | |
|---|---|---|
| `MasterGain` | `1` | Volume |
| `Loop` | `false` | Repeat when it ends |
| `StartDelay` | `0.25` | Seconds to wait before starting |
| `StartAt` | | Mixer time to start at, for syncing |
| `MaxOsc` | auto | Max sine voices to use |

### Handle

| | |
|---|---|
| `Handle.Playing` | `true` while it plays |
| `Handle.StartTime` | Mixer time it started at |
| `Handle:Stop()` | Stops it |

### Resynth.Decode(Source)

Decodes without playing, so you can do it ahead of time.

## Setup

1. Download `Resynth.rbxm` and `Resynth Converter.exe` from [Releases](../../releases).
2. Put `Resynth.rbxm` in `ReplicatedStorage`.
3. Upload [Resynth_Sine.wav](assets/Resynth_Sine.wav) and [Resynth_Noise.wav](assets/Resynth_Noise.wav) to Roblox, then paste their IDs into `Resynth.Config`.
4. Make a folder for your audio, for example `ReplicatedStorage.Audio`.

## Converting

1. Open the converter and drop in audio files.
2. Press Convert.
3. In Studio, right-click your audio folder, choose Insert from File, and pick the `.rbxmx` (or just drag the file into the Studio window)

## Notes

- Playback is client side and can use up to around 340 voices.
- Speech can sound a bit buzzy or hissy. Music works best.
- Only use audio you have the rights to.
- For everyone to hear the same thing, send the text from the server with a RemoteEvent and call `Resynth.Play` on each client.

## Building the converter

Needs [Rust](https://rustup.rs).

```
cd converter
cargo build --release
```

`converter/core` is the conversion library. `converter/app` is the window.

## License

MIT
