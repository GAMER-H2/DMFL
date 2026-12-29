//! The server's half of `examples/tasks.dmfl`, with someone who adds a task.

use std::sync::Arc;

use dmfl_sdk::{Cx, Instance, Logic, compile, scene::Value};

struct Tasks(Vec<(String, bool)>);

impl Tasks {
    fn show(&self, cx: &mut Cx) {
        let tasks = self.0.iter().enumerate().map(|(i, (text, done))| Value::map([("id", Value::from(i as f64)), ("text", text.as_str().into()), ("done", (*done).into())]));
        cx.set("tasks", Value::list(tasks));
    }
}

impl Logic for Tasks {
    fn start(&mut self, cx: &mut Cx) {
        self.show(cx);
    }

    fn call(&mut self, cx: &mut Cx, func: &str, args: &[Value], _viewer: u32) {
        match func {
            "add" => self.0.push((args[0].text(), false)),
            "toggle" => {
                if let Some(t) = self.0.get_mut(args[0].num() as usize) {
                    t.1 = !t.1;
                }
            }
            _ => return,
        }
        self.show(cx);
    }
}

fn main() {
    let src = include_str!("../../../examples/tasks.dmfl");
    let app = compile("tasks.dmfl", src, &|_| None).unwrap_or_else(|e| panic!("{e}"));
    let (mut app, _) = Instance::new(Arc::new(app), Box::new(Tasks(vec![]))).unwrap();
    println!("{}", app.title());
    app.call("add", &["Buy bread".into()], 1);
    println!("{}", app.title());
}
