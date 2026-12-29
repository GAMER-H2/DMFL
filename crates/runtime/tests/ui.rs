//! Drives an app the way a user would, with a stand-in for the server and one for the compositor.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use dmfl_runtime::{Button, Key, LayerInfo, Out, Pointer, Press, Ui};
use dmfl_sdk::{
    Cx, Instance, Logic, compile,
    scene::{Down, Up, Value},
};

struct App;
impl Logic for App {
    fn start(&mut self, cx: &mut Cx) {
        cx.set("files", Value::list((0..10_000).map(|i| Value::map([("id", Value::from(i)), ("name", format!("file {i}").into())]))));
        cx.open_doc("note", "Hello\nworld".into());
    }
    fn call(&mut self, cx: &mut Cx, func: &str, args: &[Value], _: u32) {
        match func {
            "open" => cx.set("status", format!("opened {}", args[0].text())),
            _ => cx.set("status", format!("{func} {}", args.iter().map(Value::text).collect::<Vec<_>>().join(" "))),
        }
    }
}

const SRC: &str = r##"
<script>
  import Row from "std/row"
  server let files = []
  server let status = "ready"
  client let picked = null
  client let query = ""
  client let clicks = 0
  client let naming = false
  server fn open(id)
  server fn find(text)
</script>
<window title="Test" width=400 height=300>
  <header>
    <input id="q" placeholder="Search" bind:value={query} onsubmit={() => find(query)}/>
    <button class="primary" onclick={() => clicks = clicks + 1}>Go {clicks}</button>
  </header>
  <div class="list">
    {#each files as f (f.id) virtual 28}
      <Row active={picked == f.id} onclick={() => picked = f.id} ondblclick={() => open(f.id)}>{f.name}</Row>
    {/each}
  </div>
  <textarea doc="note"></textarea>
  <footer>{status}, {picked == null ? "none" : picked}{#if picked != null}<i class="tag">picked</i>{/if}
    <button onclick={() => naming = !naming}>Name</button>{#if naming}<input bind:value={query} autofocus/>{/if}</footer>
</window>
<style>
  header { display: flex; gap: 8px; padding: 8px; }
  input { flex: 1; }
  .list { flex: 1; overflow: auto; margin: 0 8px; }
  textarea { height: 60px; padding: 6px; background: #000; }
  footer { display: flex; gap: 6px; padding: 6px 10px; border-top: 1px solid var(--line); }
  .tag { opacity: 0.6; transition: opacity 200ms; }
  .tag:hover { opacity: 1; }
</style>
"##;

struct Rig {
    server: Instance,
    ui: Ui,
    layers: HashMap<Key, LayerInfo>,
    scroll: HashMap<Key, f32>,
    painted: usize,
}

impl Rig {
    fn new() -> Self {
        let app = compile("test.dmfl", SRC, &|_| None).unwrap_or_else(|e| panic!("{e}"));
        let (server, _) = Instance::new(Arc::new(app), Box::new(App)).unwrap();
        let Some(Down::Snapshot(s)) = server.sync(1, None).pop() else { panic!() };
        let mut ui = Ui::new(*s, (400.0, 300.0), 1.0).unwrap();
        ui.activate(true);
        let mut r = Self { server, ui, layers: HashMap::new(), scroll: HashMap::new(), painted: 0 };
        r.settle();
        r
    }

    /// Draws, and carries messages to the server and back until nothing moves.
    fn settle(&mut self) {
        self.draw();
        for _ in 0..10 {
            let ups = self.ui.ups();
            if ups.is_empty() {
                break;
            }
            for u in ups {
                self.send(u);
            }
            self.draw();
        }
    }

    fn send(&mut self, u: Up) {
        if let Some(Down::Patch { from, to, ops }) = self.server.up(1, u).unwrap().patch {
            self.ui.patch(from, to, ops).unwrap();
        }
    }

    fn draw(&mut self) {
        for o in self.ui.frame(Instant::now()) {
            match o {
                Out::Layer(l) => {
                    if let Some(s) = l.scroll_to {
                        self.scroll.insert(l.key, s);
                    }
                    self.layers.insert(l.key, l);
                }
                Out::Remove(k) => drop(self.layers.remove(&k)),
                Out::Paint { damage, .. } => self.painted += (damage[2] * damage[3]) as usize,
                _ => {}
            }
        }
    }

    fn click(&mut self, x: f32, y: f32, n: u8) {
        self.ui.pointer(x, y, Pointer::Move);
        for i in 1..=n {
            self.ui.pointer(x, y, Pointer::Down(Button::Left, i));
            self.ui.pointer(x, y, Pointer::Up(Button::Left));
        }
        self.draw();
    }

    fn click_text(&mut self, t: &str, n: u8) {
        let (x, y) = self.ui.find(t).unwrap_or_else(|| panic!("no `{t}` on screen"));
        self.click(x, y, n);
    }

    fn typed(&mut self, t: &str) {
        for c in t.chars() {
            self.ui.key(&Press { key: c.to_string(), text: c.to_string(), ..Default::default() });
        }
        self.draw();
    }

    fn press(&mut self, k: &str) {
        self.ui.key(&Press { key: k.into(), ..Default::default() });
        self.draw();
    }

    fn scroller(&self) -> LayerInfo {
        self.layers.values().filter(|l| l.viewport.is_some()).max_by(|a, b| a.h.total_cmp(&b.h)).unwrap().clone()
    }
}

#[test]
fn local_work_never_asks_the_server() {
    let mut r = Rig::new();
    r.click_text("file 3", 1);
    assert_eq!(r.ui.client_var("picked"), Value::Num(3.0));
    assert!(r.ui.find("ready, 3").is_some());
    assert!(r.ui.find("picked").is_some());
    r.click_text("Go 0", 1);
    assert!(r.ui.find("Go 1").is_some());
    assert!(r.ui.ups().is_empty(), "clicking and hovering stayed here");
    r.click_text("file 2", 2);
    assert!(matches!(&r.ui.ups()[..], [Up::Call { func, args, .. }] if func == "open" && args[0] == Value::Num(2.0)));
}

#[test]
fn typing_echoes_at_once_and_is_submitted() {
    let mut r = Rig::new();
    r.click(60.0, 24.0, 1);
    r.typed("héllo");
    r.press("Backspace");
    r.press("Home");
    r.typed("x");
    assert_eq!(r.ui.client_var("query"), Value::from("xhéll"));
    assert!(r.ui.ups().is_empty());
    r.press("Enter");
    r.settle();
    assert!(r.ui.find("find xhéll, none").is_some());
}

#[test]
fn a_field_that_appears_can_take_the_focus() {
    let mut r = Rig::new();
    r.click_text("Name", 1);
    r.typed("abc");
    assert_eq!(r.ui.client_var("query"), Value::from("abc"));
    r.click_text("Name", 1);
    r.typed("d");
    assert_eq!(r.ui.client_var("query"), Value::from("abc"), "it is gone, and the keyboard with it");
}

#[test]
fn long_lists_scroll_with_rows_ahead() {
    let mut r = Rig::new();
    let l = r.scroller();
    assert_eq!(l.h, 280_000.0);
    // Scrolling by less than a page shows rows that are here already.
    r.ui.scrolled(l.key, 90.0);
    r.draw();
    assert!(r.ui.find("file 7").is_some());
    let asked = r.ui.ups().len();
    assert_eq!(asked, 0, "within the margin");
    // A jump asks for the rows there, and gets only those.
    r.ui.scrolled(l.key, 140_000.0);
    r.settle();
    assert!(r.ui.find("file 5001").is_some());
    assert!(r.ui.find("file 8").is_none());
    let (_, y) = r.ui.find("file 5001").unwrap();
    r.click(100.0, y, 1);
    assert_eq!(r.ui.client_var("picked"), Value::Num(5001.0));
}

#[test]
fn shared_text_is_reconciled() {
    let mut r = Rig::new();
    r.click(30.0, 215.0, 1);
    r.press("End");
    r.typed("!!");
    // Someone else types at the start before ours arrives.
    let ours = r.ui.ups();
    assert_eq!(ours.len(), 1, "the second edit waits for the first");
    use dmfl_sdk::scene::text::Edit;
    let theirs = Up::Edit { doc: "note".into(), base: 0, edit: Edit::replace(11, 0, 0, ">> ") };
    let Some(Down::Patch { from, to, ops }) = r.server.up(2, theirs).unwrap().patch else { panic!() };
    r.ui.patch(from, to, ops).unwrap();
    for u in ours {
        r.send(u);
    }
    r.settle();
    r.typed("?");
    r.settle();
    let Some(Down::Snapshot(s)) = r.server.sync(1, None).pop() else { panic!() };
    assert_eq!(s.docs[0].2, ">> Hello!!?\nworld");
}

#[test]
fn only_what_changed_is_drawn() {
    let mut r = Rig::new();
    r.click_text("file 1", 1);
    std::thread::sleep(Duration::from_millis(5));
    r.draw();
    r.painted = 0;
    r.draw();
    assert_eq!(r.painted, 0, "nothing changed");
    let (x, y) = r.ui.find("file 4").unwrap();
    r.ui.pointer(x, y, Pointer::Move);
    r.draw();
    assert!(r.painted > 0 && r.painted < 384 * 28 * 3, "hovering drew {} pixels", r.painted);
}
