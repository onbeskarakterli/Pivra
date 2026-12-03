//! Shared batch destination options, with optional per-image resize dimensions.
use super::processing::{Collision, Operation, Options, Resize};
use adw::prelude::*;
use pivra::image_edit::export::{Format, MAX_EDGE, Size};
use std::path::PathBuf;

pub(super) struct Controls {
    operation: Operation,
    format: gtk::DropDown,
    quality: gtk::SpinButton,
    collision: gtk::DropDown,
    percent: gtk::SpinButton,
    dimensions: Option<(
        gtk::DropDown,
        gtk::SpinButton,
        gtk::SpinButton,
        gtk::CheckButton,
    )>,
}

fn row(label: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let label = gtk::Label::builder()
        .label(label)
        .xalign(0.)
        .hexpand(true)
        .build();
    row.append(&label);
    row.append(control);
    row
}

fn spin(min: f64, max: f64, value: f64) -> gtk::SpinButton {
    let input = gtk::SpinButton::with_range(min, max, 1.);
    input.set_value(value);
    input.set_numeric(true);
    input
}

impl Controls {
    pub(super) fn new(operation: Operation, example: PathBuf) -> (gtk::Box, Self) {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let format = gtk::DropDown::from_strings(&["PNG (lossless)", "JPEG"]);
        let quality = spin(1., 100., 90.);
        let percent = spin(1., 3200., 100.);
        let collision = gtk::DropDown::from_strings(&["Skip Existing", "Keep Both", "Overwrite"]);
        let preview = gtk::Label::new(None);
        preview.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let label = preview.clone();
        let quality_control = quality.clone();
        let update = move |format: &gtk::DropDown| {
            let jpeg = format.selected() == 1;
            let format = if jpeg { Format::Jpeg(90) } else { Format::Png };
            let output = Options {
                operation,
                format,
                collision: Collision::Skip,
            }
            .output(&example);
            label.set_text(&format!("Example output · {}", output.display()));
            quality_control.set_sensitive(jpeg);
        };
        update(&format);
        format.connect_selected_notify(update);
        content.append(&row("Format", &format));
        content.append(&row("JPEG quality (white background)", &quality));
        let dimensions = match operation {
            Operation::Resize(_) => {
                let mode = gtk::DropDown::from_strings(&["Percentage", "Dimensions"]);
                let width = spin(1., f64::from(MAX_EDGE), 1920.);
                let height = spin(1., f64::from(MAX_EDGE), 1080.);
                let preserve = gtk::CheckButton::with_label("Preserve Aspect Ratio");
                preserve.set_active(true);
                let scale_row = row("Scale (%)", &percent);
                let width_row = row("Width (px)", &width);
                let height_row = row("Height (px)", &height);
                let scale = scale_row.clone();
                let w = width_row.clone();
                let h = height_row.clone();
                let ratio = preserve.clone();
                let update = move |mode: &gtk::DropDown| {
                    let dimensions = mode.selected() == 1;
                    scale.set_visible(!dimensions);
                    for control in [&w, &h] {
                        control.set_visible(dimensions);
                    }
                    ratio.set_visible(dimensions);
                };
                update(&mode);
                mode.connect_selected_notify(update);
                content.append(&row("Resize by", &mode));
                content.append(&scale_row);
                content.append(&width_row);
                content.append(&height_row);
                content.append(&preserve);
                Some((mode, width, height, preserve))
            }
            Operation::Convert(_) => {
                content.append(&row("Scale (%)", &percent));
                None
            }
            _ => None,
        };
        content.append(&row("Filename conflicts", &collision));
        content.append(&preview);
        (
            content,
            Self {
                operation,
                format,
                quality,
                collision,
                percent,
                dimensions,
            },
        )
    }

    pub(super) fn options(&self) -> Options {
        let operation = match (&self.dimensions, self.operation) {
            (Some((mode, width, height, preserve)), _) if mode.selected() == 1 => {
                width.update();
                height.update();
                let dimensions = Size(width.value_as_int(), height.value_as_int());
                Operation::Resize(if preserve.is_active() {
                    Resize::Fit(dimensions)
                } else {
                    Resize::Exact(dimensions)
                })
            }
            (_, Operation::Resize(_)) => {
                self.percent.update();
                Operation::Resize(Resize::Percent(self.percent.value()))
            }
            (_, Operation::Convert(_)) => {
                self.percent.update();
                Operation::Convert(self.percent.value())
            }
            _ => self.operation,
        };
        self.quality.update();
        Options {
            operation,
            format: if self.format.selected() == 1 {
                Format::Jpeg(self.quality.value_as_int() as u8)
            } else {
                Format::Png
            },
            collision: match self.collision.selected() {
                1 => Collision::KeepBoth,
                2 => Collision::Overwrite,
                _ => Collision::Skip,
            },
        }
    }
}
