# Pivra v0.2.9

**Status: Stable release source.** This release adds non-destructive image
editing and batch operations, thumbnail comparison and multi-selection,
Recent Media and Favorites, video A–B loops and frame export, and a
stabilization pass across the native video and thumbnail stacks.

## Image editing

- Still photos can be edited non-destructively: rotate and mirror, an
  interactive crop, resize and the existing transform actions. Editing
  controls live in a width-adaptive header group and stay stable while
  photos decode.
- Save confirms writing edits over the original PNG or JPEG, and Save As
  publishes under a new filename. Unsaved edits are protected when leaving
  the viewer, and replacing a file warns when metadata such as EXIF or ICC
  data would be lost.
- A single image can be converted to PNG or JPEG. Editing entries warn
  before editing sources above the export budget; the accepted 24 MP editing
  limit and the 64 MP viewing budget are retained.

## Selection, comparison and batch operations

- Thumbnails support multi-selection with Ctrl/Shift clicks, Ctrl+A and
  Escape, with marks kept separate from the active viewer item.
- Two marked still photos can be compared side by side with per-pane Fit,
  Fill and 100% views, wheel zoom, drag pan, reset and swap, and optional
  linked views. The comparison decodes within a bounded shared texture
  budget.
- Batch Trash, Copy To, Move To and a batch rename with preview operate on
  the marked files. Transfers offer Cancel, Skip Existing, Keep Both and
  Overwrite only when conflicts exist, and every group reverses with one
  Ctrl+Z.
- Batch image conversion applies bounded transformations and optional
  metadata removal across marked photos, with confirmed overwrite and the
  choice to write results beside the sources.

## Browsing and organization

- Recent Media records opened items in a bounded history, and Favorites
  keeps explicit favorite folders. Both appear in the empty window, which
  also shows the version label. Recording can be turned off in window
  preferences.
- Media can be sorted by name, modified date, size or file type, ascending
  or descending, with natural-name collation matching GNOME file sorting.
  Selection, marks, filter and slideshow order survive sorting.
- Files and image pixels can be copied to the desktop clipboard, and marked
  files or their absolute paths can be copied as text.
- Keyboard shortcuts are customizable, and context menus show the effective
  shortcut for each action.

## Playback and slideshow

- Videos support A–B loop endpoints with controls in the playback bar, a
  playback speed control on the Pivra OpenGL adapter, and frame export: S
  captures the displayed frame as a lossless PNG beside the video, with
  duplicate-name numbering and background completion.
- Slideshow adds shuffled playback and a configurable transition duration
  next to the existing slide and zoom transitions.
- Touchpad pinch-to-zoom is supported. Wheel navigation no longer implicitly
  seeks a playing video, and open context submenus stay stable on parent
  clicks.

## Stability and performance

- The intermittent exit crash of stock GTK video was traced to a GstPlay
  dispose race in GStreamer 1.28.9, fixed upstream in 1.28.10. The native
  retest passed on the new stack; Pivra's own GPU adapter was never exposed
  to the faulting path.
- Video resume positions are bounded, discovery reservations are released
  after worker failure, directory scans collect watched aliases in one pass
  and no longer block on replaced files, and comparison textures are budgeted
  by decoded layout.
- The thumbnail factory helper now implements the three-argument probe mode
  its Rust caller expects, so capability reporting and generation eligibility
  reflect the real factory result instead of a protocol mismatch. The probe
  is read-only and its generation protocol is unchanged.

## Compatibility and known limitations

Physical GNOME acceptance at `47b5d6d` recorded 12 passes and one failure
(previous-media navigation on the stock GTK route). That failure was the S01
crash blocker's companion case and passed after the GStreamer 1.28.10 retest.
Remaining native gates: quantitative cold/warm thumbnail traces (the S02
synthetic benchmark was discontinued by the owner; Pivra is evaluated through
normal usage), folder events and aliases on GNOME with secure decode,
physical wheel/touchpad checks on both backends, and submenu behavior on the
physical compositor. Playback-related evidence recorded before GStreamer
1.28.10 should be re-established during that acceptance pass.

Stock GTK video keeps subtitle fallback and has no playback-rate API; the
speed control requires the Pivra OpenGL adapter. Older GStreamer stacks can
still hit the GstPlay dispose crash. Complete HDR output and color-managed
editing remain open. DNG requires the optional experimental decoder and
explicit opt-in; the stable AUR package leaves that helper disabled.

GPU acceptance applies to the tested AMD configuration. Intel/NVIDIA, Vulkan
interoperability and native HDR preservation remain unverified or unsupported.
A GTK Wayland/EGL lifecycle issue remains open; Pivra defaults to XWayland
where available. Intermittent Open File and next-photo delays remain
unresolved after a paused investigation.
[Validation record](PIVRA_V0.2.9_RC_VALIDATION.md)

The Arch recipe targets `pivra 0.2.9-1`. Pivra is licensed under GPL-3.0-only.
[Package instructions](../packaging/README.md) · [License](../../LICENSE)