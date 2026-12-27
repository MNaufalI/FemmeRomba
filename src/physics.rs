const STIFFNESS: f32 = 0.085;
const DAMPING: f32 = 0.87;
const ACCEL_TORQUE: f32 = 0.42;
const AIR_DRAG_TORQUE: f32 = 0.10;
const MAX_SWING_ANGLE: f32 = 35.0;
const MIN_DERIV_SCALE: f32 = 0.25; // Minimal ~4.2ms agar turunan vx/ax tidak meledak saat dt kecil
const MAX_VELOCITY: f32 = 120.0;
const MAX_ACCEL: f32 = 80.0;
const MAX_TORQUE: f32 = 28.0;

#[derive(Default)]
pub struct DanglePhysics {
    prev_x: f32,
    prev_y: f32,
    prev_vx: f32,
    angular_velocity: f32,
    pub swing_angle: f32,
    pub vertical_stretch: f32,
}

impl DanglePhysics {
    pub fn reset(&mut self, current_x: f32, current_y: f32) {
        self.prev_x = current_x;
        self.prev_y = current_y;
        self.prev_vx = 0.0;
        self.angular_velocity = 0.0;
        self.swing_angle = 0.0;
        self.vertical_stretch = 0.0;
    }

    pub fn step(&mut self, current_x: f32, current_y: f32, frame_scale: f32) {
        let deriv_scale = frame_scale.max(MIN_DERIV_SCALE);
        let inv_scale = 1.0 / deriv_scale;

        let raw_vx = ((current_x - self.prev_x) * inv_scale).clamp(-MAX_VELOCITY, MAX_VELOCITY);
        let vy = ((current_y - self.prev_y) * inv_scale).clamp(-MAX_VELOCITY, MAX_VELOCITY);

        // Low-pass filter ringan pada kecepatan horizontal untuk meredam jitter mouse/timer
        let vx_alpha = 1.0 - (1.0 - 0.60_f32).powf(frame_scale);
        let vx = self.prev_vx + (raw_vx - self.prev_vx) * vx_alpha;
        let ax = ((vx - self.prev_vx) * inv_scale).clamp(-MAX_ACCEL, MAX_ACCEL);

        self.prev_x = current_x;
        self.prev_y = current_y;
        self.prev_vx = vx;

        let torque = ((ax * ACCEL_TORQUE) + (vx * AIR_DRAG_TORQUE)).clamp(-MAX_TORQUE, MAX_TORQUE);
        let restoring_force = -STIFFNESS * self.swing_angle;

        self.angular_velocity = (self.angular_velocity + (torque + restoring_force) * frame_scale)
            * DAMPING.powf(frame_scale);

        let next_angle = self.swing_angle + (self.angular_velocity * frame_scale);
        if next_angle.abs() > MAX_SWING_ANGLE {
            self.swing_angle = next_angle.clamp(-MAX_SWING_ANGLE, MAX_SWING_ANGLE);
            self.angular_velocity *= -0.35;
        } else {
            self.swing_angle = next_angle;
        }

        let target_stretch = (-vy * 0.0045).clamp(-0.08, 0.14);
        let stretch_alpha = 1.0 - (1.0 - 0.25_f32).powf(frame_scale);
        self.vertical_stretch += (target_stretch - self.vertical_stretch) * stretch_alpha;
    }

    pub fn decay(&mut self, frame_scale: f32) {
        let restoring_force = -STIFFNESS * self.swing_angle;
        self.angular_velocity =
            (self.angular_velocity + restoring_force * frame_scale) * 0.82_f32.powf(frame_scale);
        self.swing_angle = (self.swing_angle + self.angular_velocity * frame_scale)
            .clamp(-MAX_SWING_ANGLE, MAX_SWING_ANGLE);
        self.vertical_stretch *= 0.80_f32.powf(frame_scale);
    }
}

#[derive(Default)]
pub struct SlimeSpring {
    pub value: f32, // Negatif = memipih/mendut lebar, Positif = memanjang vertikal
    velocity: f32,
}

impl SlimeSpring {
    pub fn reset(&mut self) {
        self.value = 0.0;
        self.velocity = 0.0;
    }

    pub fn is_active(&self) -> bool {
        self.value.abs() >= 0.001 || self.velocity.abs() >= 0.001
    }

    pub fn impulse(&mut self, value_offset: f32, velocity_offset: f32) {
        self.value += value_offset;
        self.velocity += velocity_offset;
    }

    pub fn step(&mut self, stiffness: f32, damping: f32, frame_scale: f32) {
        if !self.is_active() {
            self.value = 0.0;
            self.velocity = 0.0;
            return;
        }

        let force = -stiffness * self.value;
        self.velocity = (self.velocity + force * frame_scale) * damping.powf(frame_scale);
        self.value += self.velocity * frame_scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangle_small_dt_does_not_explode() {
        let mut d = DanglePhysics::default();
        d.reset(100.0, 100.0);
        // Gerak mouse 10 px dalam 1 ms (frame_scale = 0.06)
        d.step(110.0, 100.0, 0.06);
        assert!(d.swing_angle.is_finite());
        assert!(
            d.swing_angle.abs() < 5.0,
            "swing_angle meledak menjadi {}",
            d.swing_angle
        );
    }

    #[test]
    fn slime_spring_settles_to_inactive() {
        let mut s = SlimeSpring::default();
        s.impulse(-0.22, -0.24);
        assert!(s.is_active());
        for _ in 0..200 {
            s.step(0.20, 0.83, 1.0);
        }
        assert!(!s.is_active());
        assert_eq!(s.value, 0.0);
    }
}