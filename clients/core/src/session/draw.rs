use super::*;
use crate::draw::{At, DrawLine};

const MAX_DRAWINGS: usize = 24;
const KEPT_DRAWINGS: usize = 8;

fn area(m: &Mapping, rect: [i64; 4]) -> Area {
    host::on_screen(m, rect).map(f64::from)
}

fn bounds(points: &[[f64; 2]]) -> Area {
    let side = |i: usize| {
        let all = points.iter().map(move |p| p[i]);
        (all.clone().fold(f64::MAX, f64::min), all.fold(f64::MIN, f64::max))
    };
    let ((x1, x2), (y1, y2)) = (side(0), side(1));
    [x1, y1, x2 - x1, y2 - y1]
}

fn overlaps([ax, ay, aw, ah]: Area, [bx, by, bw, bh]: Area) -> bool {
    ax <= bx + bw && bx <= ax + aw && ay <= by + bh && by <= ay + ah
}

impl<T: Transport> Client<T> {
    pub(super) fn draw(&mut self, c: &WireCommand, line: DrawLine) -> Result<(), String> {
        let seq = c.frame_seq.or(c.seq);
        let mapping = self.frames.iter().find(|(s, _)| Some(*s) == seq).map(|(_, m)| *m);
        let mapping = mapping.ok_or("no_frame_mapping");
        let d = match line {
            DrawLine::Clear => {
                self.erase(|_| true);
                return Ok(());
            }
            DrawLine::Erase(id) => {
                self.erase(|d| d.id == id);
                return Ok(());
            }
            DrawLine::EraseArea(rect) => {
                let erased = area(&mapping?, rect);
                self.erase(|d| overlaps(d.rect, erased));
                return Ok(());
            }
            DrawLine::Put(d) => d,
        };
        let m = mapping?;
        let spot = |[x, y]: [i64; 2]| {
            let [x, y, ..] = area(&m, [x, y, 0, 0]);
            [x, y]
        };
        let pointing = d.op == "point";
        let points = match d.at {
            At::Points(p) if pointing => {
                let [x, y] = spot(p[0]);
                vec![[x - 24.0, y - 24.0], [x + 24.0, y + 24.0]]
            }
            At::Points(points) => points.into_iter().map(spot).collect(),
            At::Anywhere => {
                let [x, y, w, h] = m.region;
                vec![[x + w / 2.0, y + h / 5.0]]
            }
            At::Element(n) => {
                let r = c
                    .element
                    .as_ref()
                    .filter(|r| r.n == n)
                    .ok_or("bad_command: no element table")?;
                let (_, el) = self.reread(r)?;
                let [x, y, w, h] = area(&m, [el.x, el.y, el.w, el.h]);
                match d.op.as_str() {
                    "arrow" if x - m.region[0] > 100.0 => vec![[x - 90.0, y + h / 2.0 + 50.0], [x - 6.0, y + h / 2.0]],
                    "arrow" => vec![[x + w + 90.0, y + h / 2.0 + 50.0], [x + w + 6.0, y + h / 2.0]],
                    _ => vec![[x - 4.0, y - 4.0], [x + w + 4.0, y + h + 4.0]],
                }
            }
        };
        let op = if pointing { "circle".into() } else { d.op };
        let rect = bounds(&points);
        self.check_secure(&m, &op, rect)?;
        let id = if pointing { Some("~point".into()) } else { d.id };
        let kept = self
            .drawn
            .iter()
            .filter(|o| o.keep && Some(&o.id) != id.as_ref())
            .count();
        if d.keep && kept >= KEPT_DRAWINGS {
            return Err(format!(
                "draw_limit: {KEPT_DRAWINGS} drawings are kept already, erase one first"
            ));
        }
        let reading = Duration::from_millis(60 * d.text.as_ref().map_or(0, |t| t.chars().count() as u64));
        let until = (!d.keep && op != "answer").then(|| Instant::now() + DRAWING_SHOWS + reading);
        let event = UiEvent::Ink {
            op,
            points,
            text: d.text,
            color: d.color,
            id,
            width: d.width,
            step: d.step,
        };
        self.show(event, Some(d.keep), until);
        Ok(())
    }

    pub(super) fn show(&mut self, mut event: UiEvent, keep: Option<bool>, until: Option<Instant>) {
        let UiEvent::Ink { id, points, .. } = &mut event else {
            return;
        };
        self.draw_serial += 1;
        let id = id.get_or_insert_with(|| format!("~{}", self.draw_serial)).clone();
        self.drawn.retain(|d| d.id != id);
        if self.drawn.len() >= MAX_DRAWINGS {
            let oldest = self.drawn.iter().find(|d| !d.keep).map(|d| d.id.clone());
            self.erase(|d| Some(&d.id) == oldest.as_ref());
        }
        self.drawn.push(Drawn {
            id,
            rect: bounds(points),
            keep: keep.unwrap_or(false),
            until,
        });
        self.tell(event);
    }

    pub(super) fn erase(&mut self, gone: impl Fn(&Drawn) -> bool) {
        let (gone, left) = std::mem::take(&mut self.drawn).into_iter().partition(|d| gone(d));
        self.drawn = left;
        for d in gone {
            self.tell(UiEvent::Ink {
                op: "erase".into(),
                points: Vec::new(),
                text: None,
                color: None,
                id: Some(d.id),
                width: None,
                step: None,
            });
        }
    }

    fn check_secure(&mut self, m: &Mapping, op: &str, rect: Area) -> Result<(), String> {
        fn find(nodes: &[AxNode], bad: &impl Fn([i64; 4]) -> bool) -> bool {
            nodes
                .iter()
                .any(|n| (n.secure && bad(n.rect)) || find(&n.children, bad))
        }
        let Some(target) = self.binding() else {
            return Ok(());
        };
        let Ok(tree) = self.b.ax.tree(target, m.region, m.frame) else {
            return Ok(());
        };
        let outline = matches!(op, "box" | "highlight" | "circle" | "ellipse");
        let [x, y, w, h] = rect;
        let covers = |field: [i64; 4]| {
            let field = area(m, field);
            let [fx, fy, fw, fh] = field;
            let around = outline && x <= fx && y <= fy && x + w >= fx + fw && y + h >= fy + fh;
            overlaps(rect, field) && !around
        };
        if find(&tree, &covers) {
            return Err("draw_secure_field".into());
        }
        Ok(())
    }
}
