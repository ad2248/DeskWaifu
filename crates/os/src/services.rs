use crate::{audio_input::AudioInput, clipboard::Clipboard};
use deskwaifu_sdk::{AudioStream, ClipboardWriteError, LocalFuture, OsError, OsServices};
use std::time::Duration;

#[derive(Default)]
pub struct PlatformServices {
    audio: AudioInput,
    clipboard: Clipboard,
}

impl PlatformServices {
    pub async fn shutdown(&self) {
        tokio::join!(self.audio.shutdown(), self.clipboard.shutdown());
    }
}

impl OsServices for PlatformServices {
    #[cfg(all(target_os = "linux", feature = "terminal-native"))]
    fn open_overlay(
        &self,
        settings: deskwaifu_sdk::desktop::OverlaySettings,
        catalog: deskwaifu_sdk::desktop::OverlayCatalog,
    ) -> Result<Box<dyn deskwaifu_sdk::desktop::DesktopOverlay>, String> {
        crate::desktop::open_overlay(settings, catalog)
    }

    fn capture_audio(&self, duration: Duration) -> LocalFuture<'_, Result<AudioStream, OsError>> {
        Box::pin(self.audio.capture(duration))
    }

    fn read_clipboard_text(&self) -> LocalFuture<'_, Result<Option<String>, OsError>> {
        Box::pin(self.clipboard.read())
    }

    fn write_clipboard_text(
        &self,
        text: String,
    ) -> LocalFuture<'_, Result<(), ClipboardWriteError>> {
        Box::pin(self.clipboard.write(text))
    }
}
