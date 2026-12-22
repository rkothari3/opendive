use serde::Serialize;

use opendive_client_core::host::ScreenRect;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LocalRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub fn to_overlay(rect: ScreenRect, m: &Monitor) -> Option<LocalRect> {
    let [x, y, w, h] = rect;
    let (left, top) = (x.max(m.x), y.max(m.y));
    let right = x.saturating_add(w).min(m.x + m.w);
    let bottom = y.saturating_add(h).min(m.y + m.h);
    if right <= left || bottom <= top {
        return None;
    }
    let px = |v: i32| f64::from(v) / m.scale;
    Some(LocalRect {
        x: px(left - m.x),
        y: px(top - m.y),
        w: px(right - left),
        h: px(bottom - top),
    })
}

pub fn point_to_overlay(p: [f64; 2], m: &Monitor) -> [f64; 2] {
    [(p[0] - f64::from(m.x)) / m.scale, (p[1] - f64::from(m.y)) / m.scale]
}

const GAP: i32 = 12;

pub fn place_clear(target: ScreenRect, work: ScreenRect, size: (i32, i32)) -> (i32, i32) {
    let ([tx, ty, tw, th], [wx, wy, ww, wh], (w, h)) = (target, work, size);
    let cx = |x: i32| x.clamp(wx, (wx + ww - w).max(wx));
    let cy = |y: i32| y.clamp(wy, (wy + wh - h).max(wy));
    let (mid_x, mid_y) = (cx(tx + (tw - w) / 2), cy(ty + (th - h) / 2));
    let (below, above) = (ty + th + GAP, ty - GAP - h);
    let (right, left) = (tx + tw + GAP, tx - GAP - w);
    if below >= wy && below + h <= wy + wh {
        return (mid_x, below);
    }
    if above >= wy && above + h <= wy + wh {
        return (mid_x, above);
    }
    if right >= wx && right + w <= wx + ww {
        return (right, mid_y);
    }
    if left >= wx && left + w <= wx + ww {
        return (left, mid_y);
    }
    let free = [
        (wy + wh - (ty + th), (mid_x, wy + wh - h)),
        (ty - wy, (mid_x, wy)),
        (wx + ww - (tx + tw), (wx + ww - w, mid_y)),
        (tx - wx, (wx, mid_y)),
    ];
    let best = free.iter().fold(free[0], |a, b| if b.0 > a.0 { *b } else { a });
    (cx(best.1.0), cy(best.1.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Monitor = Monitor {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
        scale: 1.0,
    };
    const LEFT: Monitor = Monitor {
        x: -2880,
        y: 0,
        w: 2880,
        h: 1800,
        scale: 1.5,
    };
    const WORK: ScreenRect = [0, 0, 1920, 1040];

    #[test]
    fn rects_scale_and_shift_per_monitor() {
        let r = to_overlay([-2880 + 150, 300, 60, 30], &LEFT).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (100.0, 200.0, 40.0, 20.0));
        assert_eq!(to_overlay([-2730, 300, 60, 30], &PLAIN), None);
        assert_eq!(point_to_overlay([-2730.0, 300.0], &LEFT), [100.0, 200.0]);
    }

    #[test]
    fn a_rect_across_monitors_is_clipped_to_each() {
        let r = [-30, 0, 60, 30];
        assert_eq!(to_overlay(r, &PLAIN).unwrap().w, 30.0);
        assert_eq!(to_overlay(r, &LEFT).unwrap().w, 20.0);
    }

    #[test]
    fn windows_go_below_then_above_then_beside() {
        let size = (400, 100);
        assert_eq!(place_clear([700, 100, 200, 40], WORK, size), (600, 152));
        assert_eq!(place_clear([700, 980, 200, 40], WORK, size), (600, 868));
        assert_eq!(
            place_clear([0, 0, 1000, 1040], WORK, size),
            (1012, 470),
            "a full-height target leaves only the side"
        );
        let (x, y) = place_clear([0, 0, 1920, 1040], WORK, size);
        assert!(x >= 0 && y >= 0 && x + 400 <= 1920 && y + 100 <= 1040);
    }

    #[test]
    fn a_target_off_the_work_area_still_lands_on_screen() {
        let (x, y) = place_clear([5000, -900, 20, 20], WORK, (400, 100));
        assert!((0..=1520).contains(&x) && (0..=940).contains(&y));
    }
}
