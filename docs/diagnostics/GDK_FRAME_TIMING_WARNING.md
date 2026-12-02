# GDK frame-timing warning

**Status.** Open native observation. The reported warning was `gdk_frame_timings_throttling_hint: runtime check failed: (self->result != GDK_FRAME_PREPARING)`. The report established no accompanying crash or repeatable visual failure.

## Source trace

In GTK 4.24.1, GDK owns the frame timing and expects it to have left PREPARING before assigning a throttling hint. `gdk_frame_clock_start()` can assign the initial hint if the clock is at stage NONE and the current timing lacks a hint. The after-paint path emits the signal, marks a painting attempt that remained PREPARING as skipped, then supplies a hint if the clock is still running. The warning alone does not identify the calling path, surface, or compositor event.

Pivra never invokes that helper. The photo transition attaches an after-paint callback and uses one bounded GTK tick callback to animate a retained render node; it detaches them on clear, replacement and resize. The minimap listens for allocation changes after paint without advancing the frame clock. The GPU video sink limits outstanding presentations to two, posts them to the GTK main context, and cancels retired presentations before disposing the sink or unrealizing the video surface. These paths can prompt redraws; source inspection did not demonstrate a Pivra state transition that leaves GDK in PREPARING. [GTK frame clock](https://gitlab.gnome.org/GNOME/gtk/-/blob/4.24.1/gdk/gdkframeclock.c) · [GTK timings](https://gitlab.gnome.org/GNOME/gtk/-/blob/4.24.1/gdk/gdkframetimings.c) · [Photo transition](../../src/photo_transition.rs) · [Minimap](../../src/minimap.rs) · [Video presentation](../../native/video/gtkgstpaintable.c)

## Focused control

`slideshow_probe --development-slideshow-effects` passed all eight transitions, Fit/Fill, paint and cleanup under Xvfb/xfwm4, software OpenGL and the isolated GTK 4.24.1 EGL configuration control build. The exact frame timing warning occurred zero times. The test used injected photo textures. This invocation did not run a video or exercise a native monitor, display refresh or VRR. The separate controlled A–B playback tests and the physical acceptance history are recorded in the project checkpoint. No renderer, timing or refresh policy changed for this investigation. [Probe](../../examples/slideshow_probe.rs) · [Progress](../development/V0.2.9_PROGRESS.md)

## If it recurs

First record the media and action at occurrence, GTK and compositor versions, `XDG_SESSION_TYPE`, whether the application used Wayland or XWayland, renderer, refresh rate and whether VRR was active. Include window moves, fullscreen transitions, or video/slideshow switch if relevant. Preserve terminal output and note any actual visual symptom. For a repeatable case with GTK debug symbols, put a breakpoint at `gdk_frame_timings_throttling_hint` conditional on `self->result == GDK_FRAME_PREPARING`. Capture `bt full` and the current frame result and clock stage. This differentiates startup from after-paint without suppressing GDK's warning or changing GPU behavior. Physical GNOME reproduction remains pending.
