//! Random changes to an app's state must leave every client with the tree a new client would get.

use std::sync::Arc;

use dmfl_sdk::{
    Cx, Instance, Logic, apply, compile,
    scene::{Down, Kind, Node, Op, Up, Value, text::Edit},
};

struct Nothing;
impl Logic for Nothing {
    fn call(&mut self, cx: &mut Cx, func: &str, args: &[Value], _: u32) {
        cx.set(func.trim_start_matches("set_"), args[0].clone());
    }
}

const SRC: &str = r#"
<script>
  import Row from "std/row"
  server let items = []
  server let mode = "a"
  server let tag = "t"
  client let picked = null
  client let query = ""
  server fn set_items(v)
  server fn set_mode(v)
  server fn set_tag(v)
</script>
<window title="Things {tag}" width=400>
  <h1>{tag}: {items.length}</h1>
  {#if mode == "a"}
    <p>mode a</p>
    {#each items as item, i (item.id)}
      {#if item.on}<b onclick={() => picked = item.id}>on {i}</b>{/if}
      <Row active={picked == item.id} onclick={() => picked = item.id}>
        {i} {item.name} {tag}
        {#each item.sub as s}<i>{s}</i>{/each}
      </Row>
    {/each}
  {:else if mode == "b"}
    <div class="scroll">
      {#each items as item (item.id) virtual 20}
        <div class="line {item.name}" onclick={() => picked = item.name}>{item.name}</div>
      {/each}
    </div>
  {/if}
  {#if contains(tag, query)}<p>match</p>{:else}<p>none</p>{/if}
  <footer>{tag}</footer>
</window>
"#;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n.max(1)
    }
}

fn items(r: &mut Rng, n: usize) -> Value {
    let mut ids: Vec<usize> = (0..n * 2).collect();
    for i in 0..ids.len() {
        let j = r.below(ids.len());
        ids.swap(i, j);
    }
    Value::list(ids[..r.below(n + 1)].iter().map(|id| {
        let sub = Value::list((0..r.below(3)).map(|x| Value::from(x)));
        Value::map([("id", Value::from(*id)), ("name", Value::from(format!("n{}", r.below(3)))), ("on", Value::Bool(r.below(2) == 0)), ("sub", sub)])
    }))
}

/// Ids differ between a tree that changed and one that was built, and so may the order of props.
fn strip(n: &Node) -> Node {
    let mut n = n.clone();
    n.id = 0;
    n.props.sort_by(|a, b| a.0.cmp(&b.0));
    n.locals.sort_by_key(|l| l.0);
    n.children = n.children.iter().map(strip).collect();
    n
}

fn snapshot(i: &Instance) -> dmfl_sdk::scene::Snapshot {
    match i.sync(1, None).pop() {
        Some(Down::Snapshot(s)) => *s,
        _ => panic!("no snapshot"),
    }
}

#[test]
fn patched_and_fresh_trees_are_equal() {
    let app = Arc::new(compile("things.dmfl", SRC, &|_| None).unwrap());
    let mut r = Rng(7);
    let (mut inst, _) = Instance::new(app.clone(), Box::new(Nothing)).unwrap();
    let mut client = snapshot(&inst).root;
    let mut state: Vec<(&str, Value)> = vec![];
    for step in 0..3000 {
        let (f, v) = match r.below(5) {
            0 => ("set_mode", Value::from(["a", "b", "c"][r.below(3)])),
            1 => ("set_tag", Value::from(format!("t{}", r.below(4)))),
            _ => ("set_items", items(&mut r, 12)),
        };
        state.retain(|s| s.0 != f);
        state.push((f, v.clone()));
        let out = inst.up(1, Up::Call { func: f.into(), args: vec![v], seen: 0 }).unwrap();
        if let Some(Down::Patch { ops, .. }) = out.patch {
            for op in &ops {
                assert!(apply(&mut client, op), "step {step}: {op:?} doesn't fit");
            }
        }
        let (mut fresh, _) = Instance::new(app.clone(), Box::new(Nothing)).unwrap();
        for (f, v) in &state {
            fresh.call(f, std::slice::from_ref(v), 1);
        }
        assert_eq!(strip(&client), strip(&snapshot(&fresh).root), "step {step}");
        assert_eq!(client, snapshot(&inst).root);
    }
}

#[test]
fn a_change_sends_only_what_it_touches() {
    let app = Arc::new(compile("things.dmfl", SRC, &|_| None).unwrap());
    let (mut inst, _) = Instance::new(app, Box::new(Nothing)).unwrap();
    let row = |id: usize, name: String| Value::map([("id", Value::from(id)), ("name", name.into())]);
    let list = |changed: usize| Value::list((0..10_000).map(|i| row(i, if i == changed { "changed".into() } else { format!("file {i}") })));
    inst.call("set_mode", &["b".into()], 1);
    inst.call("set_items", &[list(usize::MAX)], 1);
    let root = snapshot(&inst).root;
    fn find(n: &Node, k: Kind) -> Option<&Node> {
        if n.kind == k { Some(n) } else { n.children.iter().find_map(|c| find(c, k)) }
    }
    let l = find(&root, Kind::List).unwrap();
    assert_eq!(l.children.len(), 40, "only the first rows are sent");

    // One row of 10,000 changes: its class, its text, and the value its handler reads.
    let Some(Down::Patch { ops, .. }) = inst.call("set_items", &[list(3)], 1).patch else { panic!() };
    assert_eq!(ops.len(), 3, "{ops:?}");
    // A row nobody looks at changes: nothing to send.
    let Some(Down::Patch { ops, .. }) = inst.call("set_items", &[list(5000)], 1).patch else { panic!() };
    assert_eq!(ops.len(), 3, "only row 3 changing back: {ops:?}");
    // Scrolling asks for others.
    let out = inst.up(1, Up::Range { list: l.id, first: 4990, last: 5030 }).unwrap();
    let Some(Down::Patch { ops, .. }) = out.patch else { panic!() };
    assert_eq!(ops.iter().filter(|o| matches!(o, Op::Insert { .. })).count(), 40);
    assert_eq!(ops.iter().filter(|o| matches!(o, Op::Remove { .. })).count(), 40);
}

#[test]
fn reconnecting_gets_what_was_missed() {
    let app = Arc::new(compile("things.dmfl", SRC, &|_| None).unwrap());
    let (mut inst, _) = Instance::new(app, Box::new(Nothing)).unwrap();
    let had = inst.revision();
    let mut client = snapshot(&inst).root;
    for i in 0..5 {
        inst.call("set_tag", &[format!("x{i}").into()], 1);
    }
    let missed = inst.sync(1, Some(had));
    assert_eq!(missed.len(), 5);
    for d in missed {
        let Down::Patch { ops, .. } = d else { panic!("not a patch") };
        ops.iter().for_each(|o| assert!(apply(&mut client, o)));
    }
    assert_eq!(client, snapshot(&inst).root);
    assert_eq!(inst.title(), "Things x4");
    assert!(matches!(inst.sync(1, Some(had + 999))[..], [Down::Snapshot(_)]));
    for i in 0..400 {
        inst.call("set_tag", &[format!("y{i}").into()], 1);
    }
    assert!(matches!(inst.sync(1, Some(had))[..], [Down::Snapshot(_)]));
}

#[test]
fn clients_cannot_call_what_is_not_declared() {
    let app = Arc::new(compile("things.dmfl", SRC, &|_| None).unwrap());
    let (mut inst, _) = Instance::new(app, Box::new(Nothing)).unwrap();
    assert!(inst.up(1, Up::Call { func: "secret".into(), args: vec![], seen: 0 }).is_err());
    assert!(inst.up(1, Up::Call { func: "set_tag".into(), args: vec![], seen: 0 }).is_err());
    assert!(inst.up(1, Up::Edit { doc: "none".into(), base: 0, edit: Edit::default() }).is_err());
    assert!(inst.up(1, Up::Range { list: 99, first: 5, last: 0 }).unwrap().patch.is_none());
}
