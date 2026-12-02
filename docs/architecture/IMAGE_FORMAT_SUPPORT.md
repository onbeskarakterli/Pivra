# Image format coverage

Pivra admits catalog entries by extension, checks the decoded MIME separately, and registers desktop opening for JPEG and PNG only. The regular decoder is Glycin 3.0.8 with an installed matching MIME loader, mandatory Bubblewrap and seccomp. The PNG/JPEG entries in the controlled environment use `glycin-image-rs`. Installing a loader for a different format does not change the application allowlist.

| Format | Catalog extensions | Desktop MIME | Full-size rendering and dependencies | Thumbnail | Animation | Details panel |
| --- | --- | --- | --- | --- | --- | --- |
| JPEG | jpg, jpeg | image/jpeg | Confirmed native. Glycin JPEG loader. | Standard path | Still | Size and available EXIF |
| PNG | png | image/png | Confirmed native. Glycin PNG loader. | Standard path | Still, or APNG when detected | Size and available EXIF |
| WebP | webp | — | Conditional on a Glycin WebP loader. | Standard path, conditional | VP8X animation flag and decoder frame delays | Size and available EXIF |
| GIF | gif | — | Conditional on a Glycin GIF loader. The prior stable native acceptance covered GIF playback. | Standard path, conditional | Secure timed frames when provided | Size and available EXIF |
| APNG | apng, png | PNG association only | Conditional on a Glycin PNG/APNG loader that supports frames. | Standard path, conditional | Bounded pre-IDAT `acTL` detection and decoder frame delays | Size and available EXIF |
| AVIF | avif | — | Conditional on a matching Glycin loader and its AV1 backend. | Standard path, conditional | Still-frame path | Size and available EXIF |
| HEIF / HEIC | heif, heic | — | Conditional on a matching Glycin loader and its codec backend for that file. | Standard path, conditional | Still-frame path | Size and available EXIF |
| TIFF | tif, tiff | — | Conditional on a Glycin TIFF loader. | Standard path, conditional | Still-frame path | Size and available EXIF |
| BMP | bmp | — | Conditional on a Glycin BMP loader. | Standard path, conditional | Still | Size and available EXIF |
| JPEG XL | — | — | Outside the extension and decoded MIME allowlists. | — | — | — |
| SVG | — | — | Outside both allowlists. | — | — | — |
| ICO | — | — | Outside both allowlists. | — | — | — |
| PSD | — | — | Outside both allowlists. | — | — | — |
| OpenRaster | — | — | Outside both allowlists. | — | — | — |
| DNG | dng | — | Experimental only. `PIVRA_EXPERIMENTAL_DNG=1` requires a working LibRaw helper under Bubblewrap. The Arch package leaves the helper off by default. | Experimental visible-strip generation downsizes the sandboxed frame in memory. | Still | Generic file details; the helper provides dimensions through the frame. |
| Other camera RAW | — | — | CR2/CR3, NEF, ARW, RAF, ORF and RW2 are outside admission. | — | — | — |

The standard thumbnail path validates existing cache files and uses the selected provider. GNOME can generate only when its installed thumbnailer accepts the source URI and MIME. Freedesktop generation uses the same secure loader family as the full-size path with separate limits. A conditional row does not imply fresh thumbnail generation or animation on all systems. The photo details implementation reads dimensions and available bounded EXIF from the secure loader. It omits camera and exposure fields when the loader does not expose them. [Discovery](../../src/discovery.rs) · [Image loader](../../src/image_loader.rs) · [Animation](../../src/animation.rs) · [Thumbnail pipeline](../../src/thumbnail_strip.rs) · [Metadata](../../src/media_information.rs) · [Desktop entry](../../data/io.github.onbeskarakterli.Pivra.desktop)

## Validation and next gate

- Two discovery tests passed for cancellation and a disappearing entry during enumeration. They do not test codecs.
- The existing secure probe built successfully and returned 77 at the first PNG. It recognized the PNG content, then the mandatory Bubblewrap loader exited before returning a frame. JPEG, EXIF, texture output and the remaining secure cases did not run in that invocation. Old native results remain separate. [Image fixtures](../../tests/fixtures/images/README.md) · [v0.2.8 validation](../releases/PIVRA_V0.2.8_RC_VALIDATION.md)
- Run `cargo run --locked --example image_probe` on native GNOME for the repository's JPEG, PNG, orientation and malformed fixtures. Before enabling any new format, verify its matching loader and codec dependencies, full rendering, thumbnail generation and safe rejection using small openly licensed fixtures on the actual distribution. No format or package dependency was added in this audit.
