use std::f32::consts::{PI, TAU};
use crate::physics::{DanglePhysics, SlimeSpring};

const TURN_SPEED: f32 = 6.0;
const DROP_GRAVITY: f32 = 1.35;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WorkArea {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ScreenMetrics {
    pub work_area: WorkArea,
    pub monitor_height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MotionState {
    Bottom,
    TurnBottomLeft,
    Left,
    TurnTopLeft,
    Top,
    TurnTopRight,
    Right,
    TurnBottomRight,
    Dragging,
    Snapping,
    SlimeDropping,
    PoolEmerging,
}

pub struct PetMotionController {
    dangle: DanglePhysics,
    slime_spring: SlimeSpring,
    aspect_ratio: f64,
    scale_percent: f64,
    state: MotionState,
    post_snap_state: MotionState,
    work_area: WorkArea,
    monitor_height: i32,
    base_speed: f32,
    phase: f32,

    drag_offset_x: f32,
    drag_offset_y: f32,
    snap_target_x: f32,
    snap_target_y: f32,
    snap_target_angle: f32,

    drop_vy: f32,
    drop_target_y: f32,
    emerge_start_depth: f32,
    emerge_progress: f32,

    pub x: f32,
    pub y: f32,
    pub angle: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub tilt_angle: f32,
    pub drag_blend: f32,
    pub submerge_y: f32, // > 0 mendorong badan ke bawah garis tepi (efek kolam air)
    pub pet_width: i32,
    pub pet_height: i32,
    pub canvas_size: i32,
}

impl PetMotionController {
    pub fn new(orig_width: u32, orig_height: u32, metrics: ScreenMetrics, scale_percent: f64) -> Self {
        let mut controller = Self {
            dangle: DanglePhysics::default(),
            slime_spring: SlimeSpring::default(),
            aspect_ratio: orig_width as f64 / orig_height.max(1) as f64,
            scale_percent,
            state: MotionState::Bottom,
            post_snap_state: MotionState::Bottom,
            work_area: metrics.work_area,
            monitor_height: metrics.monitor_height,
            base_speed: 1.5,
            phase: 0.0,
            drag_offset_x: 0.0,
            drag_offset_y: 0.0,
            snap_target_x: 0.0,
            snap_target_y: 0.0,
            snap_target_angle: 0.0,
            drop_vy: 0.0,
            drop_target_y: 0.0,
            emerge_start_depth: 0.0,
            emerge_progress: 0.0,
            x: 0.0,
            y: 0.0,
            angle: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            tilt_angle: 0.0,
            drag_blend: 0.0,
            submerge_y: 0.0,
            pet_width: 48,
            pet_height: 48,
            canvas_size: 74,
        };
        controller.apply_screen_metrics(metrics, true);
        controller
    }

    pub fn is_dragging(&self) -> bool {
        self.state == MotionState::Dragging
    }

    pub fn is_interacting(&self) -> bool {
        matches!(
            self.state,
            MotionState::Dragging
                | MotionState::Snapping
                | MotionState::SlimeDropping
                | MotionState::PoolEmerging
        ) || self.slime_spring.is_active()
    }

    pub fn center_point(&self) -> (i32, i32) {
        let half = self.canvas_size as f32 * 0.5;
        ((self.x + half).round() as i32, (self.y + half).round() as i32)
    }

    pub fn apply_screen_metrics(&mut self, metrics: ScreenMetrics, reset_to_start: bool) {
        let old_bottom_edge =
            (self.work_area.bottom - self.canvas_size).max(self.work_area.top) as f32;
        let resolution_changed = reset_to_start
            || self.monitor_height != metrics.monitor_height
            || self.work_area.width() != metrics.work_area.width();

        self.work_area = metrics.work_area;
        self.monitor_height = metrics.monitor_height.max(1);

        if resolution_changed {
            // Skala dari tinggi monitor utuh agar ukuran pet tidak berubah saat taskbar hilang/muncul
            self.pet_height = ((self.monitor_height as f64 * self.scale_percent) as i32).max(48);
            self.pet_width = ((self.pet_height as f64 * self.aspect_ratio) as i32).max(48);
            // Margin 1.55x agar slime splat lebar (~1.46x) tetap bebas terpotong
            self.canvas_size = (self.pet_width.max(self.pet_height) as f64 * 1.55).ceil() as i32;
            self.base_speed = (self.work_area.width() as f32 * 0.0014).max(1.5);
        }

        let min_x = self.work_area.left as f32;
        let max_x = (self.work_area.right - self.canvas_size).max(self.work_area.left) as f32;
        let min_y = self.work_area.top as f32;
        let new_bottom_edge =
            (self.work_area.bottom - self.canvas_size).max(self.work_area.top) as f32;

        if reset_to_start {
            self.state = MotionState::Bottom;
            self.angle = 0.0;
            self.drag_blend = 0.0;
            self.submerge_y = 0.0;
            self.slime_spring.reset();
            self.x = max_x;
            self.y = new_bottom_edge;
            return;
        }

        let bottom_delta = new_bottom_edge - old_bottom_edge;

        match self.state {
            MotionState::Bottom | MotionState::SlimeDropping | MotionState::PoolEmerging => {
                self.x = self.x.clamp(min_x, max_x);
                if resolution_changed {
                    // Resolusi/DPI berubah -> reposisi bersih tanpa memicu efek jatuh/kolam palsu
                    self.y = new_bottom_edge;
                    self.drop_vy = 0.0;
                    self.submerge_y = 0.0;
                    self.angle = 0.0;
                    self.state = MotionState::Bottom;
                } else if bottom_delta > 4.0 {
                    // Taskbar menghilang -> jatuh bebas seperti slime
                    self.drop_target_y = new_bottom_edge;
                    self.drop_vy = 0.0;
                    self.submerge_y = 0.0;
                    self.angle = 0.0;
                    self.state = MotionState::SlimeDropping;
                } else if bottom_delta < -4.0 {
                    // Taskbar muncul lagi -> muncul perlahan dari bawah permukaan taskbar
                    self.y = new_bottom_edge;
                    self.angle = 0.0;
                    self.emerge_start_depth = (self.pet_height as f32 * 0.95).max(-bottom_delta);
                    self.submerge_y = self.emerge_start_depth;
                    self.emerge_progress = 0.0;
                    self.slime_spring.reset();
                    self.state = MotionState::PoolEmerging;
                } else if self.state == MotionState::SlimeDropping {
                    self.drop_target_y = new_bottom_edge;
                } else {
                    self.y = new_bottom_edge;
                }
            }
            MotionState::TurnBottomLeft => {
                self.x = min_x;
                self.y = new_bottom_edge;
            }
            MotionState::TurnTopLeft => {
                self.x = min_x;
                self.y = min_y;
            }
            MotionState::TurnTopRight => {
                self.x = max_x;
                self.y = min_y;
            }
            MotionState::TurnBottomRight => {
                self.x = max_x;
                self.y = new_bottom_edge;
            }
            MotionState::Snapping => match self.post_snap_state {
                MotionState::Bottom => {
                    self.snap_target_x = self.snap_target_x.clamp(min_x, max_x);
                    self.snap_target_y = new_bottom_edge;
                }
                MotionState::Left => {
                    self.snap_target_x = min_x;
                    self.snap_target_y = self.snap_target_y.clamp(min_y, new_bottom_edge);
                }
                MotionState::Top => {
                    self.snap_target_x = self.snap_target_x.clamp(min_x, max_x);
                    self.snap_target_y = min_y;
                }
                MotionState::Right => {
                    self.snap_target_x = max_x;
                    self.snap_target_y = self.snap_target_y.clamp(min_y, new_bottom_edge);
                }
                _ => {}
            },
            MotionState::Dragging => {}
            MotionState::Left => {
                self.x = min_x;
                self.y = self.y.clamp(min_y, new_bottom_edge);
            }
            MotionState::Top => {
                self.x = self.x.clamp(min_x, max_x);
                self.y = min_y;
            }
            MotionState::Right => {
                self.x = max_x;
                self.y = self.y.clamp(min_y, new_bottom_edge);
            }
        }
    }

    pub fn start_drag(&mut self, cursor_x: i32, cursor_y: i32) {
        self.drag_offset_x = cursor_x as f32 - self.x;
        self.drag_offset_y = cursor_y as f32 - self.y;
        self.submerge_y = 0.0;
        self.drop_vy = 0.0;
        self.slime_spring.reset();
        self.state = MotionState::Dragging;
        self.dangle.reset(self.x, self.y);
    }

    pub fn update_drag(&mut self, cursor_x: i32, cursor_y: i32) {
        if self.state != MotionState::Dragging {
            return;
        }
        self.x = cursor_x as f32 - self.drag_offset_x;
        self.y = cursor_y as f32 - self.drag_offset_y;
    }

    pub fn end_drag(&mut self) {
        if self.state != MotionState::Dragging {
            return;
        }

        let left = self.work_area.left as f32;
        let top = self.work_area.top as f32;
        let right_edge = (self.work_area.right - self.canvas_size).max(self.work_area.left) as f32;
        let bottom_edge = (self.work_area.bottom - self.canvas_size).max(self.work_area.top) as f32;

        let clamped_x = self.x.clamp(left, right_edge);
        let clamped_y = self.y.clamp(top, bottom_edge);

        let d_bottom = (bottom_edge - clamped_y).abs();
        let d_top = (top - clamped_y).abs();
        let d_left = (left - clamped_x).abs();
        let d_right = (right_edge - clamped_x).abs();

        let min_dist = d_bottom.min(d_top).min(d_left.min(d_right));

        if min_dist == d_bottom {
            self.snap_target_x = clamped_x;
            self.snap_target_y = bottom_edge;
            self.snap_target_angle = 0.0;
            self.post_snap_state = MotionState::Bottom;
        } else if min_dist == d_left {
            self.snap_target_x = left;
            self.snap_target_y = clamped_y;
            self.snap_target_angle = 90.0;
            self.post_snap_state = MotionState::Left;
        } else if min_dist == d_top {
            self.snap_target_x = clamped_x;
            self.snap_target_y = top;
            self.snap_target_angle = 180.0;
            self.post_snap_state = MotionState::Top;
        } else {
            self.snap_target_x = right_edge;
            self.snap_target_y = clamped_y;
            self.snap_target_angle = 270.0;
            self.post_snap_state = MotionState::Right;
        }

        self.state = MotionState::Snapping;
    }

    pub fn update(&mut self, delta_seconds: f32, paused: bool) {
        let frame_scale = delta_seconds.clamp(0.001, 0.05) * 60.0;

        match self.state {
            MotionState::Dragging => {
                self.advance_phase(0.24 * frame_scale);
                let drag_wave = self.phase.sin();

                self.dangle.step(self.x, self.y, frame_scale);
                self.angle = lerp_angle(self.angle, 0.0, smooth_factor(0.22, frame_scale));
                self.drag_blend += (1.0 - self.drag_blend) * smooth_factor(0.25, frame_scale);

                self.scale_y = 1.0 + (drag_wave * 0.12) + self.dangle.vertical_stretch;
                self.scale_x = 1.0 - (drag_wave * 0.10) - (self.dangle.vertical_stretch * 0.8);
                self.tilt_angle = self.dangle.swing_angle;
            }
            MotionState::Snapping => {
                self.advance_phase(0.20 * frame_scale);
                let snap_wave = self.phase.sin();
                let snap_t = smooth_factor(0.20, frame_scale);
                // Putar sudut lebih cepat daripada drag_blend turun ke 0 agar kaki tidak terpotong di tengah udara
                let angle_t = smooth_factor(0.28, frame_scale);

                self.dangle.decay(frame_scale);
                self.x += (self.snap_target_x - self.x) * snap_t;
                self.y += (self.snap_target_y - self.y) * snap_t;
                self.angle = lerp_angle(self.angle, self.snap_target_angle, angle_t);

                let angle_err = shortest_angle_diff(self.angle, self.snap_target_angle).abs();
                let target_blend = if angle_err > 15.0 { 0.75 } else { 0.0 };
                self.drag_blend +=
                    (target_blend - self.drag_blend) * smooth_factor(0.22, frame_scale);

                self.scale_y = 1.0 + (snap_wave * 0.10) + self.dangle.vertical_stretch;
                self.scale_x = 1.0 - (snap_wave * 0.08) - (self.dangle.vertical_stretch * 0.8);
                self.tilt_angle = self.dangle.swing_angle;

                let arrived_pos = (self.x - self.snap_target_x).abs() < 1.5
                    && (self.y - self.snap_target_y).abs() < 1.5;
                let arrived_angle = angle_err < 1.5;
                let arrived_blend = self.drag_blend < 0.03;

                if arrived_pos && arrived_angle && arrived_blend {
                    self.x = self.snap_target_x;
                    self.y = self.snap_target_y;
                    self.angle = self.snap_target_angle;
                    self.drag_blend = 0.0;
                    self.state = self.post_snap_state;
                }
            }
            MotionState::SlimeDropping => self.update_slime_drop(frame_scale),
            MotionState::PoolEmerging => self.update_pool_emerge(frame_scale),
            _ => self.update_walking(frame_scale, paused),
        }
    }

    fn update_slime_drop(&mut self, frame_scale: f32) {
        let gravity = DROP_GRAVITY * (self.monitor_height as f32 / 1080.0).max(0.5);
        self.drop_vy += gravity * frame_scale;
        self.y += self.drop_vy * frame_scale;

        // Memanjang vertikal saat jatuh bebas di udara
        let fall_stretch = (self.drop_vy * 0.022).clamp(0.0, 0.28);
        self.scale_y = 1.0 + fall_stretch;
        self.scale_x = 1.0 - fall_stretch * 0.65;
        self.tilt_angle *= 0.80_f32.powf(frame_scale);
        self.drag_blend = 0.0;
        self.submerge_y = 0.0;

        if self.y >= self.drop_target_y {
            self.y = self.drop_target_y;
            self.drop_vy = 0.0;
            // Impuls hentakan kuat: langsung memipih lebar lalu memantul kenyal
            self.slime_spring.reset();
            self.slime_spring.impulse(-0.22, -0.24);
            self.state = MotionState::Bottom;
        }
    }

    fn update_pool_emerge(&mut self, frame_scale: f32) {
        // Muncul perlahan (~0.65 detik) dengan kurva cubic ease-out seperti mengapung di air
        self.emerge_progress = (self.emerge_progress + 0.026 * frame_scale).min(1.0);
        let t = self.emerge_progress;
        let ease = 1.0 - (1.0 - t).powi(3);

        self.submerge_y = self.emerge_start_depth * (1.0 - ease);
        self.drag_blend = 0.0;

        // Riak elastis & goyangan lembut saat menembus permukaan air
        let ripple = (t * PI * 2.5).sin() * (1.0 - t);
        self.scale_y = 1.0 + ripple * 0.16;
        self.scale_x = 1.0 - ripple * 0.13;
        self.tilt_angle = (t * PI * 3.0).sin() * (1.0 - t) * 6.5;

        if t >= 1.0 {
            self.submerge_y = 0.0;
            self.slime_spring.reset();
            self.slime_spring.impulse(-0.08, -0.06); // Guncangan lembut saat mendarat di atas taskbar
            self.state = MotionState::Bottom;
        }
    }

    fn update_walking(&mut self, frame_scale: f32, paused: bool) {
        self.slime_spring.step(0.20, 0.83, frame_scale);
        let jelly = self.slime_spring.value.clamp(-0.44, 0.30);

        if paused {
            // Saat pause, selesaikan pantulan slime tanpa memajukan langkah jalan
            self.scale_y = (1.0 + jelly).clamp(0.54, 1.38);
            self.scale_x = (1.0 - jelly * 0.92).clamp(0.70, 1.46);
            self.submerge_y = 0.0;
            return;
        }

        self.advance_phase(0.10 * frame_scale);
        let wave = self.phase.sin();

        // Gabungkan langkah normal + pantulan slime pasca-jatuh
        self.scale_y = (1.0 + wave * 0.12 + jelly).clamp(0.54, 1.38);
        self.scale_x = (1.0 - wave * 0.10 - jelly * 0.92).clamp(0.70, 1.46);
        self.tilt_angle = self.phase.cos() * 3.0;
        self.submerge_y = 0.0;

        // Sedikit tertahan sepersekian detik tepat saat memipih penuh, lalu melaju normal
        let splat_slow = (1.0 + jelly * 2.0).clamp(0.15, 1.0);
        let step_speed = self.base_speed * (1.0 + wave * 0.35) * splat_slow * frame_scale;
        let turn_step = TURN_SPEED * frame_scale;

        let left = self.work_area.left as f32;
        let top = self.work_area.top as f32;
        let right_edge = (self.work_area.right - self.canvas_size).max(self.work_area.left) as f32;
        let bottom_edge = (self.work_area.bottom - self.canvas_size).max(self.work_area.top) as f32;

        match self.state {
            MotionState::Bottom => {
                self.x -= step_speed;
                self.y = bottom_edge;
                if self.x <= left {
                    self.x = left;
                    self.state = MotionState::TurnBottomLeft;
                }
            }
            MotionState::TurnBottomLeft => {
                self.angle += turn_step;
                if self.angle >= 90.0 {
                    self.angle = 90.0;
                    self.state = MotionState::Left;
                }
            }
            MotionState::Left => {
                self.y -= step_speed;
                self.x = left;
                if self.y <= top {
                    self.y = top;
                    self.state = MotionState::TurnTopLeft;
                }
            }
            MotionState::TurnTopLeft => {
                self.angle += turn_step;
                if self.angle >= 180.0 {
                    self.angle = 180.0;
                    self.state = MotionState::Top;
                }
            }
            MotionState::Top => {
                self.x += step_speed;
                self.y = top;
                if self.x >= right_edge {
                    self.x = right_edge;
                    self.state = MotionState::TurnTopRight;
                }
            }
            MotionState::TurnTopRight => {
                self.angle += turn_step;
                if self.angle >= 270.0 {
                    self.angle = 270.0;
                    self.state = MotionState::Right;
                }
            }
            MotionState::Right => {
                self.y += step_speed;
                self.x = right_edge;
                if self.y >= bottom_edge {
                    self.y = bottom_edge;
                    self.state = MotionState::TurnBottomRight;
                }
            }
            MotionState::TurnBottomRight => {
                self.angle += turn_step;
                if self.angle >= 360.0 {
                    self.angle = 0.0;
                    self.state = MotionState::Bottom;
                }
            }
            _ => {}
        }
    }

    fn advance_phase(&mut self, delta: f32) {
        self.phase += delta;
        if self.phase >= TAU {
            self.phase -= TAU;
        }
    }
}

fn smooth_factor(factor_at_60fps: f32, frame_scale: f32) -> f32 {
    1.0 - (1.0 - factor_at_60fps).powf(frame_scale)
}

fn shortest_angle_diff(from: f32, to: f32) -> f32 {
    let diff = (to - from + 180.0).rem_euclid(360.0) - 180.0;
    if diff < -180.0 {
        diff + 360.0
    } else {
        diff
    }
}

fn lerp_angle(from: f32, to: f32, t: f32) -> f32 {
    (from + shortest_angle_diff(from, to) * t).rem_euclid(360.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics_1080p(bottom: i32) -> ScreenMetrics {
        ScreenMetrics {
            work_area: WorkArea {
                left: 0,
                top: 0,
                right: 1920,
                bottom,
            },
            monitor_height: 1080,
        }
    }

    #[test]
    fn resolution_change_does_not_trigger_slime_drop() {
        let mut ctrl = PetMotionController::new(379, 235, metrics_1080p(1040), 0.085);
        let metrics_1440p = ScreenMetrics {
            work_area: WorkArea {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1400,
            },
            monitor_height: 1440,
        };
        ctrl.apply_screen_metrics(metrics_1440p, false);
        assert_eq!(ctrl.state, MotionState::Bottom);
        assert_eq!(ctrl.submerge_y, 0.0);
    }

    #[test]
    fn taskbar_hide_triggers_slime_drop_and_settles_while_paused() {
        let mut ctrl = PetMotionController::new(379, 235, metrics_1080p(1040), 0.085);
        ctrl.apply_screen_metrics(metrics_1080p(1080), false);
        assert_eq!(ctrl.state, MotionState::SlimeDropping);

        let start_x = ctrl.x;
        for _ in 0..240 {
            ctrl.update(1.0 / 60.0, true);
        }
        assert_eq!(ctrl.state, MotionState::Bottom);
        assert!(!ctrl.is_interacting());
        assert_eq!(ctrl.x, start_x);
    }

    #[test]
    fn angle_helpers_handle_negative_angles() {
        assert!((shortest_angle_diff(350.0, 10.0) - 20.0).abs() < 1e-4);
        assert!((shortest_angle_diff(-10.0, 10.0) - 20.0).abs() < 1e-4);
        assert!((lerp_angle(350.0, 10.0, 0.5) - 0.0).abs() < 1e-4);
    }
}