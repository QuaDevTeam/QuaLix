use godot::prelude::*;
use qualix::Decoder;
use std::io::Cursor;

struct QuaLixExtension;

#[gdextension]
unsafe impl ExtensionLibrary for QuaLixExtension {}

// Retain the host's copy-on-write asset instead of cloning the full movie.
struct Asset(PackedByteArray);
impl AsRef<[u8]> for Asset {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

#[derive(GodotClass)]
#[class(base=RefCounted, init)]
struct QuaLixClip {
    decoder: Option<Decoder<Cursor<Asset>>>,
}

#[godot_api]
impl QuaLixClip {
    #[func]
    fn open(&mut self, asset: PackedByteArray, budget_bytes: i64) -> bool {
        let Ok(budget) = usize::try_from(budget_bytes) else {
            return false;
        };
        match Decoder::open(Cursor::new(Asset(asset)), budget) {
            Ok(dec) => {
                self.decoder = Some(dec);
                true
            }
            Err(e) => {
                godot_error!("QuaLix: {e}");
                false
            }
        }
    }

    #[func]
    fn info(&self) -> VarDictionary {
        let Some(d) = &self.decoder else {
            return VarDictionary::new();
        };
        let h = d.info();
        vdict! { "width" => h.width, "height" => h.height, "fps_num" => h.fps_num,
        "fps_den" => h.fps_den, "frames" => h.frames, "color" => h.color as u32 }
    }

    /// Returns an owned array for the host, including all packed HDR bits.
    #[func]
    fn decode(&mut self, frame: u32) -> PackedByteArray {
        let Some(d) = &mut self.decoder else {
            return PackedByteArray::new();
        };
        match d.decode(frame) {
            Ok(f) => PackedByteArray::from(f.pixels),
            Err(e) => {
                godot_error!("QuaLix: {e}");
                PackedByteArray::new()
            }
        }
    }

    #[func]
    fn close(&mut self) {
        self.decoder = None;
    }
}
