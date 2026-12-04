
pub static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { if !$crate::QUIET.load(std::sync::atomic::Ordering::Relaxed) { eprintln!($($t)*); } };
}

pub mod song;
pub mod v4;
pub mod format;
pub mod audio;
pub mod analysis;
pub mod voices;
pub mod mode;
pub mod noise;
pub mod fit;
pub mod sim;
pub mod stereo;
pub mod score;
pub mod pipeline;

pub use song::*;
pub use v4::*;
pub use format::*;
pub use audio::*;
pub use analysis::*;
pub use voices::*;
pub use mode::*;
pub use noise::*;
pub use fit::*;
pub use sim::*;
pub use stereo::*;
pub use score::*;
pub use pipeline::*;
