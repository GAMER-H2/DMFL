//! What developers see when something is wrong.

use dmfl_compiler::compile;
use dmfl_scene::{Value, vm::{Effect, Vm}};

fn error(src: &str) -> String {
    match compile("app.dmfl", src, &|_| None) {
        Ok(_) => panic!("compiled: {src}"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn errors_name_the_place_and_the_fix() {
    for (src, want) in [
        ("<window>\n  <p>{nope}</p>\n</window>", "app.dmfl:2:7: there is no variable `nope`"),
        ("<window><p>hi</window>", "<p> is never closed"),
        ("<script>let x = 1</script><window></window>", "say where this lives"),
        ("<script>server let x = 1</script><window><button onclick={() => x = 2}>a</button></window>", "lives on the server"),
        ("<style>p { float: left; }</style><window></window>", "`float` is not supported"),
        ("<style>\np:nth-child(2) { color: #fff; }</style><window></window>", "app.dmfl:2:1"),
        ("<window><marquee foo=1></marquee></window>", "no attribute `foo`"),
        ("<window><p onclick={go()}>a</p></window>", "write a handler as"),
        ("<script>client let q = \"\"</script><window>{#each q as x}<p>{x}</p>{/each}</window>", "depends on client state"),
        ("<script>server fn go(a)</script><window><p onclick={() => go()}>a</p></window>", "`go` takes 1 values, not 0"),
        ("<window><Thing/></window>", "<Thing> is not imported"),
        ("<p>a</p>", "an app is one <window>"),
        ("<script>client let a = \"x</script><window></window>", "never ends"),
    ] {
        let e = error(src);
        assert!(e.contains(want), "{src}\n  gave: {e}\n  want: {want}");
    }
}

#[test]
fn warns_when_a_fast_path_waits_for_the_server() {
    let src = "<script>server fn look(x)</script><window><p onhover={() => look(1)} onclick={() => look(2)}>a</p></window>";
    let app = compile("app.dmfl", src, &|_| None).unwrap();
    assert_eq!(app.warnings.len(), 1);
    assert!(app.warnings[0].text.contains("onhover calls the server"));
}

/// Runs a function and returns its result and effects.
fn run(body: &str, args: &[Value]) -> (anyhow::Result<Value>, Vec<Effect>, Value) {
    let src = format!("<script>client let v = 0\nserver fn send(a, b)\nclient fn f(a, b) {{ {body} }}\nclient fn fib(n) {{ if (n < 2) return n; return fib(n - 1) + fib(n - 2) }}</script><window></window>");
    let app = compile("app.dmfl", &src, &|_| None).unwrap_or_else(|e| panic!("{e}"));
    let mut vm = Vm::new(&app.program).unwrap();
    let r = vm.call(0, args);
    (r, vm.effects(), vm.client(0))
}

#[test]
fn code_does_what_it_says() {
    let n = |x: f64| Value::Num(x);
    let list = Value::list([n(1.0), n(2.0), n(3.0)]);
    for (body, want) in [
        ("return 1 + 2 * 3 - 4 / 2", n(5.0)),
        ("return (1 + 2) * 3 % 5", n(4.0)),
        ("return \"a\" + 1 + true", "a1true".into()),
        ("return `n is ${a.length}, ${b ? 'yes' : 'no'}`", "n is 3, no".into()),
        ("let s = 0; for (x of a) { if (x == 2) { s += 10 } else s += x } return s", n(14.0)),
        ("for (x of a) { if (x == 2) return x } return null", n(2.0)),
        ("return a[1] + a[99]", n(2.0)),
        ("return b || \"or\"", "or".into()),
        ("return a && b", Value::Null),
        ("return {x: [1, {y: 5}]}.x[1].y", n(5.0)),
        ("return fib(12)", n(144.0)),
        ("return join(slice(a, -2), '-')", "2-3".into()),
        ("return plural(1, 'file', 'files') + bytes(1536000)", "1 file1.5 MB".into()),
        ("return !contains(lower('ABC'), 'b')", Value::Bool(false)),
    ] {
        assert_eq!(run(body, &[list.clone(), Value::Null]).0.unwrap(), want, "{body}");
    }
    let (_, effects, v) = run("v = a; if (v) { send(a, [b, max(1, 2)]) }", &[n(4.0), n(5.0)]);
    assert_eq!(v, n(4.0));
    assert_eq!(effects, [Effect::Call("send".into(), vec![n(4.0), Value::list([n(5.0), n(2.0)])])]);
}

#[test]
fn runaway_code_is_stopped() {
    assert!(run("return fib(60)", &[]).0.is_err());
    assert!(run("return f(a, b)", &[]).0.is_err());
    let big = Value::list((0..1000).map(|_| Value::Null));
    assert!(run("let s = 'x'; for (x of a) { s = s + s } return s", std::slice::from_ref(&big)).0.is_err());
    assert!(run("for (x of a) { for (y of a) { for (z of a) { v = z } } }", &[big]).0.is_err());
}
