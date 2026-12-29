//! Draws an app without a server or a screen: `cargo run --example shot -- FILE.dmfl OUT.png [NAME=JSON-LIKE ...]`.
//! Server state can be given in the language's own syntax through a `server let`.

use std::{path::Path, sync::Arc, time::Instant};

use dmfl_runtime::{Out, Ui};
use dmfl_sdk::{Cx, Instance, Logic, compile, scene::{Down, Value}};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

struct Nothing;
impl Logic for Nothing {
    fn call(&mut self, _: &mut Cx, _: &str, _: &[Value], _: u32) {}
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = Path::new(&a[1]).parent().unwrap().to_path_buf();
    let app = compile(&a[1], &std::fs::read_to_string(&a[1]).unwrap(), &|p| std::fs::read_to_string(dir.join(p)).ok()).unwrap_or_else(|e| panic!("{e}"));
    let size = (app.program.window.width, app.program.window.height);
    let (inst, _) = Instance::new(Arc::new(app), Box::new(Nothing)).unwrap();
    let Some(Down::Snapshot(s)) = inst.sync(1, None).pop() else { panic!() };
    let t = Instant::now();
    let mut ui = Ui::new(*s, size, 1.0).unwrap();
    let mut layers: Vec<_> = ui.frame(Instant::now()).into_iter().filter_map(|o| if let Out::Layer(l) = o { Some(l) } else { None }).collect();
    println!("first frame after {:?}, {} layers", t.elapsed(), layers.len());
    layers.sort_by_key(|l| l.order);
    let mut out = Pixmap::new(size.0 as u32, size.1 as u32).unwrap();
    for l in &layers {
        let (mut x, mut y, mut p) = (l.x, l.y, l.parent);
        while let Some(k) = p {
            let l = layers.iter().find(|l| l.key == k).unwrap();
            (x, y, p) = (x + l.x, y + l.y, l.parent);
        }
        let paint = PixmapPaint { opacity: l.opacity, ..Default::default() };
        let mut src = ui.pixels(l.key).unwrap().clone();
        if let Some((w, h)) = l.viewport {
            src = src.clone_rect(tiny_skia::IntRect::from_xywh(0, 0, w as u32, (h as u32).min(src.height())).unwrap()).unwrap();
        }
        out.draw_pixmap(x as i32, y as i32, src.as_ref(), &paint, Transform::identity(), None);
    }
    out.save_png(&a[2]).unwrap();
}
