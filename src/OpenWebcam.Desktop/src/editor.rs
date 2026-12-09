use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, FontId, Frame, Layout, RichText, Sense, Stroke,
    TextureHandle, Ui, Vec2, pos2, vec2,
};
use std::borrow::Cow;

use crate::{
    capture::{Device, Mode},
    processing::{Adjustments, Appearance},
    runtime::{Action, UiModel},
};

const WINDOW: Color32 = Color32::from_rgb(17, 20, 23);
const PANEL: Color32 = Color32::from_rgb(25, 30, 33);
const PREVIEW: Color32 = Color32::from_rgb(11, 14, 16);
const BORDER: Color32 = Color32::from_rgb(48, 59, 63);
const TEXT: Color32 = Color32::from_rgb(231, 239, 239);
const MUTED: Color32 = Color32::from_rgb(163, 177, 180);
const ACCENT: Color32 = Color32::from_rgb(159, 216, 194);
const ACTION: Color32 = Color32::from_rgb(37, 84, 72);
const WARNING: Color32 = Color32::from_rgb(243, 172, 148);
const PANEL_GAP: f32 = 14.0;
const TWO_COLUMN_WIDTH: f32 = 690.0;
const STUDIO_CONTROLS_HEIGHT: f32 = 300.0;
const MIN_PREVIEW_HEIGHT: f32 = 164.0;
const MAX_PREVIEW_HEIGHT: f32 = 500.0;
const OUTPUT_SIZES: [(u32, u32); 3] = [(640, 480), (1280, 720), (1920, 1080)];
const OUTPUT_RATES: [u32; 3] = [24, 30, 60];

pub struct Editor;

impl Editor {
    pub fn configure(ctx: &egui::Context) {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = WINDOW;
        visuals.window_fill = PANEL;
        visuals.extreme_bg_color = PREVIEW;
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = ACTION;
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(36, 44, 48);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(36, 44, 48);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(46, 58, 60);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(46, 58, 60);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, MUTED);
        visuals.widgets.active.bg_fill = ACTION;
        visuals.widgets.active.weak_bg_fill = ACTION;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);

        ctx.set_theme(egui::ThemePreference::Dark);
        ctx.set_visuals(visuals);
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.interact_size.y = 28.0;
            style.spacing.button_padding = vec2(10.0, 4.0);
            style.spacing.slider_width = 130.0;
        });
    }

    pub fn show(
        &mut self,
        root: &mut Ui,
        model: &mut UiModel,
        preview: Option<&TextureHandle>,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(WINDOW)
                    .inner_margin(egui::Margin::symmetric(18, 14)),
            )
            .show(root, |ui| {
                show_header(ui, model);
                ui.add_space(8.0);
                let preview_limit = (ui.available_height() - STUDIO_CONTROLS_HEIGHT)
                    .clamp(MIN_PREVIEW_HEIGHT, MAX_PREVIEW_HEIGHT);
                egui::ScrollArea::vertical()
                    .id_salt("editor-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        if width >= TWO_COLUMN_WIDTH {
                            let inspector_width = (width * 0.35).clamp(280.0, 372.0);
                            let studio_width = width - inspector_width - PANEL_GAP;
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = PANEL_GAP;
                                column(ui, studio_width, |ui| {
                                    show_studio(ui, model, preview, preview_limit, &mut actions);
                                });
                                column(ui, inspector_width, |ui| {
                                    show_inspector(ui, model, &mut actions);
                                });
                            });
                        } else {
                            show_studio(ui, model, preview, preview_limit, &mut actions);
                            ui.add_space(PANEL_GAP - ui.spacing().item_spacing.y);
                            show_inspector(ui, model, &mut actions);
                        }
                    });
            });
        actions
    }
}

fn show_header(ui: &mut Ui, model: &UiModel) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("OpenWebcam").size(25.0).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (status, color) = if model.output_active {
                ("Virtual camera live", ACCENT)
            } else {
                ("Virtual camera off", MUTED)
            };
            ui.label(RichText::new(status).color(color));
        });
    });
    ui.separator();
    if let Some(error) = &model.error {
        ui.label(RichText::new(error).color(WARNING));
    } else if !model.status.is_empty() {
        ui.horizontal(|ui| {
            if model.busy {
                ui.spinner();
            }
            ui.label(RichText::new(&model.status).color(MUTED));
        });
    }
}

fn column(ui: &mut Ui, width: f32, contents: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.x = 8.0;
        contents(ui);
    });
}

fn panel(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(8)
        .inner_margin(13)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            contents(ui);
        });
}

fn show_studio(
    ui: &mut Ui,
    model: &mut UiModel,
    preview: Option<&TextureHandle>,
    preview_limit: f32,
    actions: &mut Vec<Action>,
) {
    panel(ui, |ui| {
        ui.horizontal(|ui| {
            section_title(ui, "Preview");
            if let Some(fps) = model
                .measured_fps
                .filter(|fps| fps.is_finite() && model.capture_active)
            {
                ui.label(RichText::new(format!("{fps:.1} FPS")).color(ACCENT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if model.capture_active {
                    "Stop preview"
                } else {
                    "Start preview"
                };
                let enabled = !model.busy
                    && (model.capture_active || model.source.is_none() || model.mode.is_some());
                if ui.add_enabled(enabled, Button::new(label)).clicked() {
                    actions.push(Action::TogglePreview);
                }
            });
        });

        show_preview(ui, model, preview, preview_limit);
        show_source_picker(ui, model, actions);
    });

    ui.add_space(PANEL_GAP - ui.spacing().item_spacing.y);
    panel(ui, |ui| show_output(ui, model, actions));
}

fn show_preview(ui: &mut Ui, model: &UiModel, preview: Option<&TextureHandle>, height_limit: f32) {
    let width = ui.available_width();
    let height = (width * 9.0 / 16.0).clamp(MIN_PREVIEW_HEIGHT, height_limit);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Processed preview"));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6, PREVIEW);

    if let Some(texture) = preview.filter(|_| model.capture_active) {
        let bounds = rect.shrink(1.0);
        let size = texture.resolution_vec2();
        let scale = (bounds.width() / size.x).min(bounds.height() / size.y);
        let image_rect = egui::Rect::from_center_size(bounds.center(), size * scale);
        painter.image(
            texture.id(),
            image_rect,
            egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let message = if model.capture_active {
            "Waiting for a frame"
        } else {
            "Select a source and start the preview"
        };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(14.0),
            MUTED,
        );
    }
    painter.rect_stroke(rect, 6, Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
}

fn show_source_picker(ui: &mut Ui, model: &UiModel, actions: &mut Vec<Action>) {
    let mut source = model.source;
    let mut mode = model.mode;
    let selected_source = source
        .filter(|&index| index < model.devices.len())
        .map_or(Cow::Borrowed("Test pattern"), |index| {
            device_label(&model.devices, index)
        });
    let selected_mode = if source.is_none() {
        String::from("Generated")
    } else {
        mode.and_then(|index| model.modes.get(index))
            .map_or_else(|| String::from("Select mode"), format_mode)
    };
    let field_width = ((ui.available_width() - 88.0) * 0.5).max(110.0);
    ui.add_enabled_ui(!model.busy, |ui| {
        ui.with_layout(Layout::left_to_right(Align::Max), |ui| {
            ui.vertical(|ui| {
                ui.set_width(field_width);
                let label = field_label(ui, "Source");
                let chooser = ComboBox::from_id_salt("source")
                    .width(field_width)
                    .selected_text(selected_source.as_ref())
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut source, None, "Test pattern");
                        for index in 0..model.devices.len() {
                            let label = device_label(&model.devices, index);
                            ui.selectable_value(&mut source, Some(index), label.as_ref());
                        }
                    });
                chooser.response.labelled_by(label.id);
            });
            ui.vertical(|ui| {
                ui.set_width(field_width);
                let label = field_label(ui, "Capture format");
                let enabled =
                    model.source.is_some() && !model.modes.is_empty() && !model.capture_active;
                let response = ui.add_enabled_ui(enabled, |ui| {
                    let chooser = ComboBox::from_id_salt("capture-format")
                        .width(field_width)
                        .selected_text(selected_mode)
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .show_ui(ui, |ui| {
                            for (index, item) in model.modes.iter().enumerate() {
                                ui.selectable_value(&mut mode, Some(index), format_mode(item));
                            }
                        });
                    chooser.response.labelled_by(label.id)
                });
                if model.capture_active && model.source.is_some() {
                    response
                        .inner
                        .on_disabled_hover_text("Stop the preview to change the capture format.");
                }
            });
            if ui
                .button("Refresh")
                .on_hover_text("Refresh camera list")
                .clicked()
            {
                actions.push(Action::RefreshDevices);
            }
        });
    });

    if source != model.source {
        actions.push(Action::SelectSource(source));
    } else if let Some(mode) = mode.filter(|mode| Some(*mode) != model.mode) {
        actions.push(Action::SelectMode(mode));
    }
}

fn device_label(devices: &[Device], index: usize) -> Cow<'_, str> {
    let device = &devices[index];
    let peers = devices
        .iter()
        .enumerate()
        .filter(|(_, other)| other.name == device.name);
    if peers.clone().nth(1).is_none() {
        return Cow::Borrowed(&device.name);
    }

    let ordinal = peers
        .filter(|(other_index, other)| {
            (other.id.as_str(), *other_index) < (device.id.as_str(), index)
        })
        .count()
        + 1;
    Cow::Owned(format!("{} ({ordinal})", device.name))
}

fn format_mode(mode: &Mode) -> String {
    let rate = if mode.fps > 0.0 {
        format!("{:.2} FPS", mode.fps)
    } else {
        "Default rate".to_owned()
    };
    format!("{}×{} · {rate} · {}", mode.width, mode.height, mode.format)
}

fn show_output(ui: &mut Ui, model: &mut UiModel, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        section_title(ui, "Virtual camera");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if model.virtual_installed {
                let button_text = if model.output_active {
                    "Stop virtual camera"
                } else {
                    "Start virtual camera"
                };
                let mut button = Button::new(button_text).min_size(Vec2::new(152.0, 30.0));
                if model.capture_active && !model.output_active {
                    button = button.fill(ACTION).stroke(Stroke::new(1.0, ACCENT));
                }
                let enabled = !model.busy && (model.capture_active || model.output_active);
                if ui.add_enabled(enabled, button).clicked() {
                    actions.push(Action::ToggleOutput);
                }
            } else if ui
                .add_enabled(!model.busy, Button::new("Check installation"))
                .clicked()
            {
                actions.push(Action::RefreshRegistration);
            }
        });
    });
    ui.label(
        RichText::new("In Streamlabs, add a Video Capture Device and select OpenWebcam.")
            .color(MUTED),
    );

    ui.add_enabled_ui(!model.busy && !model.output_active, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let label = field_label(ui, "Output resolution");
                let mut size = (model.output.width, model.output.height);
                let chooser = ComboBox::from_id_salt("output-size")
                    .width(130.0)
                    .selected_text(format!("{} × {}", size.0, size.1))
                    .show_ui(ui, |ui| {
                        for (width, height) in OUTPUT_SIZES {
                            ui.selectable_value(
                                &mut size,
                                (width, height),
                                format!("{width} × {height}"),
                            );
                        }
                    });
                chooser.response.labelled_by(label.id);
                (model.output.width, model.output.height) = size;
            });
            ui.vertical(|ui| {
                let label = field_label(ui, "Output frame rate");
                let chooser = ComboBox::from_id_salt("output-fps")
                    .width(92.0)
                    .selected_text(format!("{} FPS", model.output.fps))
                    .show_ui(ui, |ui| {
                        for fps in OUTPUT_RATES {
                            ui.selectable_value(&mut model.output.fps, fps, format!("{fps} FPS"));
                        }
                    });
                chooser.response.labelled_by(label.id);
            });
        });
    });

    if !model.virtual_installed {
        ui.label(
            RichText::new(
                "Run Install-VirtualCamera.cmd to make OpenWebcam available in Streamlabs.",
            )
            .color(WARNING),
        );
    } else if model.output_active {
        ui.label(
            RichText::new("Stop the virtual camera to change its output format.").color(MUTED),
        );
    }
}

fn show_inspector(ui: &mut Ui, model: &mut UiModel, actions: &mut Vec<Action>) {
    panel(ui, |ui| {
        section_title(ui, "Appearance");
        ComboBox::from_id_salt("appearance")
            .width(ui.available_width())
            .selected_text(appearance_label(&model.appearance))
            .show_ui(ui, |ui| {
                for appearance in [
                    Appearance::Camera,
                    Appearance::Monochrome,
                    Appearance::Silhouette,
                    Appearance::StillImage,
                ] {
                    let label = appearance_label(&appearance);
                    ui.selectable_value(&mut model.appearance, appearance, label);
                }
            });
        if model.appearance == Appearance::StillImage {
            if let Some(name) = &model.still_name {
                ui.add(egui::Label::new(RichText::new(name).color(MUTED)).truncate());
            }
            if ui
                .add_enabled(
                    !model.busy && !model.image_loading,
                    Button::new("Choose image…"),
                )
                .clicked()
            {
                actions.push(Action::ChooseStillImage);
            }
        }
    });

    ui.add_space(PANEL_GAP - ui.spacing().item_spacing.y);
    panel(ui, |ui| {
        ui.horizontal(|ui| {
            section_title(ui, "Image adjustments");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("Reset")
                    .on_hover_text("Restore default image adjustments")
                    .clicked()
                {
                    model.adjustments = Adjustments::default();
                }
            });
        });

        let label_width = 70.0;
        let column_gap = 8.0;
        let numeric_field_width = ui.spacing().interact_size.x;
        let rail_width = (ui.available_width()
            - label_width
            - column_gap
            - ui.spacing().item_spacing.x
            - numeric_field_width)
            .max(96.0);
        let image = &mut model.adjustments;
        egui::Grid::new("image-adjustments")
            .num_columns(2)
            .min_col_width(label_width)
            .spacing(vec2(column_gap, 5.0))
            .show(ui, |ui| {
                ui.spacing_mut().slider_width = rail_width;
                slider_row(ui, "Zoom", &mut image.zoom, 0..=100);
                slider_row(ui, "Pan", &mut image.pan, -100..=100);
                slider_row(ui, "Tilt", &mut image.tilt, -100..=100);
                slider_row(ui, "Brightness", &mut image.brightness, -100..=100);
                slider_row(ui, "Contrast", &mut image.contrast, -100..=100);
                slider_row(ui, "Sharpness", &mut image.sharpness, 0..=100);
                slider_row(ui, "Saturation", &mut image.saturation, -100..=100);
            });
        ui.checkbox(&mut image.mirror, "Mirror horizontally");
    });

    ui.add_space(PANEL_GAP - ui.spacing().item_spacing.y);
    panel(ui, |ui| show_hardware(ui, model, actions));
}

fn appearance_label(appearance: &Appearance) -> &'static str {
    match appearance {
        Appearance::Camera => "Camera",
        Appearance::Monochrome => "Monochrome",
        Appearance::Silhouette => "Silhouette",
        Appearance::StillImage => "Still image",
    }
}

fn slider_row(ui: &mut Ui, label: &str, value: &mut i32, range: std::ops::RangeInclusive<i32>) {
    let label = ui.label(label);
    ui.add(egui::Slider::new(value, range).step_by(1.0))
        .labelled_by(label.id);
    ui.end_row();
}

fn show_hardware(ui: &mut Ui, model: &mut UiModel, actions: &mut Vec<Action>) {
    egui::CollapsingHeader::new(
        RichText::new("Advanced camera controls")
            .size(15.0)
            .strong(),
    )
    .id_salt("advanced-camera-controls")
    .show(ui, |ui| {
        if model.controls.is_empty() {
            let message = match (model.capture_active, model.source.is_some()) {
                (_, false) => "Select a camera to use hardware controls.",
                (false, true) => "Start the camera preview to load its hardware controls.",
                (true, true) => "This camera doesn’t expose hardware controls.",
            };
            ui.label(RichText::new(message).color(MUTED));
        }

        ui.add_enabled_ui(!model.busy, |ui| {
            for control in &mut model.controls {
                ui.push_id(control.property, |ui| {
                    let label = ui
                        .horizontal(|ui| {
                            let label = ui.label(control.name);
                            if control.supports_auto {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !control.supports_manual {
                                        ui.label(RichText::new("Automatic").color(MUTED));
                                    } else if ui
                                        .checkbox(&mut control.automatic, "Auto")
                                        .accessible_name(format!("Automatic {}", control.name))
                                        .clicked()
                                    {
                                        actions.push(Action::SetControl {
                                            property: control.property,
                                            value: control.value,
                                            automatic: control.automatic,
                                        });
                                    }
                                });
                            }
                            label
                        })
                        .inner;
                    if control.supports_manual {
                        let slider =
                            egui::Slider::new(&mut control.value, control.min..=control.max)
                                .step_by(f64::from(control.step).max(1.0));
                        let response = ui
                            .add_enabled(!control.automatic, slider)
                            .labelled_by(label.id);
                        if response.drag_stopped() || (response.changed() && !response.dragged()) {
                            actions.push(Action::SetControl {
                                property: control.property,
                                value: control.value,
                                automatic: false,
                            });
                        }
                    }
                    ui.separator();
                });
            }
        });
    });
}

fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(15.5).strong());
}

fn field_label(ui: &mut Ui, text: &str) -> egui::Response {
    ui.label(RichText::new(text).size(12.0).color(MUTED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    fn draw(
        ctx: &egui::Context,
        editor: &mut Editor,
        model: &mut UiModel,
        size: Vec2,
        events: Vec<Event>,
    ) -> (FullOutput, Vec<Action>) {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..RawInput::default()
            },
            |ui| actions = editor.show(ui, model, None),
        );
        output.textures_delta.clear();
        (output, actions)
    }

    fn position_of_label(output: &FullOutput, label: &str) -> Option<Pos2> {
        fn find(shape: &Shape, label: &str) -> Option<Pos2> {
            match shape {
                Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }

        output.shapes.iter().find_map(|paint| {
            find(&paint.shape, label).filter(|position| paint.clip_rect.contains(*position))
        })
    }

    #[test]
    fn compact_window_keeps_the_image_adjustments_visible() {
        let ctx = egui::Context::default();
        Editor::configure(&ctx);
        let (output, _) = draw(
            &ctx,
            &mut Editor,
            &mut UiModel::default(),
            vec2(740.0, 560.0),
            Vec::new(),
        );
        for label in [
            "Zoom",
            "Pan",
            "Tilt",
            "Brightness",
            "Contrast",
            "Sharpness",
            "Saturation",
        ] {
            assert!(
                position_of_label(&output, label).is_some(),
                "{label} is clipped"
            );
        }
    }

    #[test]
    fn all_image_sliders_update_their_named_adjustments() {
        use egui::accesskit::{Action as AccessibleAction, ActionData, ActionRequest};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Editor::configure(&ctx);
        let mut editor = Editor;
        let mut model = UiModel::default();
        let size = vec2(1100.0, 750.0);
        let (output, _) = draw(&ctx, &mut editor, &mut model, size, Vec::new());
        let tree = output
            .platform_output
            .accesskit_update
            .expect("accessibility tree");

        let events = [
            ("Zoom", 12.0),
            ("Pan", -23.0),
            ("Tilt", 31.0),
            ("Brightness", -42.0),
            ("Contrast", 54.0),
            ("Sharpness", 73.0),
            ("Saturation", -88.0),
        ]
        .into_iter()
        .map(|(name, value)| {
            let label = tree
                .nodes
                .iter()
                .find_map(|(id, node)| {
                    (node.role() == egui::Role::Label && node.value() == Some(name)).then_some(*id)
                })
                .expect("image adjustment label");
            let (slider, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == egui::Role::Slider && node.labelled_by().contains(&label)
                })
                .expect("labelled slider");
            let width = node.bounds().expect("slider bounds").width();
            assert!(width >= 180.0, "{name} rail uses only {width} points");
            Event::AccessKitActionRequest(ActionRequest {
                action: AccessibleAction::SetValue,
                target_tree: tree.tree_id,
                target_node: *slider,
                data: Some(ActionData::NumericValue(value)),
            })
        })
        .collect();
        draw(&ctx, &mut editor, &mut model, size, events);
        assert_eq!(
            model.adjustments,
            Adjustments {
                zoom: 12,
                pan: -23,
                tilt: 31,
                brightness: -42,
                contrast: 54,
                sharpness: 73,
                saturation: -88,
                mirror: false,
            }
        );
    }

    #[test]
    fn preview_and_virtual_camera_buttons_dispatch_their_actions() {
        let ctx = egui::Context::default();
        Editor::configure(&ctx);
        let mut editor = Editor;
        let mut model = UiModel {
            virtual_installed: true,
            status: "Previewing the test pattern".into(),
            ..UiModel::default()
        };
        let size = vec2(1100.0, 750.0);

        for (label, preview_active) in [("Start preview", false), ("Start virtual camera", true)] {
            model.capture_active = preview_active;
            let (output, _) = draw(&ctx, &mut editor, &mut model, size, Vec::new());
            let position = position_of_label(&output, label).expect("button is visible");
            let button = |pressed| Event::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            draw(
                &ctx,
                &mut editor,
                &mut model,
                size,
                vec![Event::PointerMoved(position), button(true)],
            );
            let (_, actions) = draw(&ctx, &mut editor, &mut model, size, vec![button(false)]);
            assert!(
                matches!(
                    (preview_active, actions.as_slice()),
                    (false, [Action::TogglePreview]) | (true, [Action::ToggleOutput])
                ),
                "{label} did not dispatch its action"
            );
        }

        model.output_active = true;
        let (output, _) = draw(&ctx, &mut editor, &mut model, size, Vec::new());
        for label in [
            "Stop virtual camera",
            "Output resolution",
            "Output frame rate",
        ] {
            assert!(
                position_of_label(&output, label).is_some(),
                "{label} is clipped"
            );
        }
    }
}
