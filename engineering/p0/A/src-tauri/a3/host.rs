mod runtime;

use runtime::Task;
use std::{
    env, fs,
    io::{self, BufRead, Write},
    process, thread,
    time::{Duration, Instant},
};

fn main() {
    runtime::check_profile();
    let mode = std::env::args().nth(1).unwrap();
    match mode.as_str() {
        "worker" => worker(),
        "shared" | "dedicated" => runtime::serve(mode == "shared"),
        _ => panic!("invalid experiment mode"),
    }
}

// JSON lines through anonymous pipes. Closing the parent's input terminates
// the process even with tasks outstanding. The tasks have no grandchildren.
fn worker() {
    let scope: u8 = env::args().nth(2).unwrap().parse().unwrap();
    for line in io::stdin().lock().lines() {
        let task: Task = serde_json::from_str(&line.unwrap()).unwrap();
        assert_eq!(task.scope, scope);
        // Independent witness of actual receipt, including the lost-ack case.
        writeln!(
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(format!("received-{}", process::id()))
                .unwrap(),
            "{}",
            task.id
        )
        .unwrap();
        if task.lose_ack {
            process::exit(17);
        }
        println!("accepted {}", task.id);
        thread::spawn(move || {
            let began = Instant::now();
            while began.elapsed() < Duration::from_millis(4) {
                std::hint::spin_loop();
            }
            thread::sleep(Duration::from_millis(task.delay));
            println!("done {}", task.id);
        });
    }
}
