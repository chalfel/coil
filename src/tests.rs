//! Tests of the executor, timers, channels and TCP over loopback.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::runtime::{Handle, Runtime};
use crate::timers::Timers;

const LOCAL: [u8; 4] = [127, 0, 0, 1];

fn runtime() -> (Runtime, Handle) {
    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(_) => panic!("no runtime"),
    };
    let handle = runtime.handle();
    (runtime, handle)
}

fn millis(count: u64) -> Duration {
    Duration::from_millis(count)
}

// ---- The timer heap

#[test]
fn timers_pop_in_order() {
    let mut timers = Timers::new();
    let deadlines = [50u64, 10, 40, 10, 30, 20, 60, 5, 5, 45];
    let mut i = 0;
    while i < deadlines.len() {
        timers.push(deadlines[i], i);
        i += 1;
    }
    assert!(timers.next() == Some(5));
    assert!(timers.pop_due(4).is_none());
    let mut last = 0;
    let mut count = 0;
    while let Some(task) = timers.pop_due(100) {
        assert!(deadlines[task] >= last);
        last = deadlines[task];
        count += 1;
    }
    assert!(count == 10 && timers.len() == 0 && timers.next().is_none());
}

#[test]
fn timers_pop_only_what_is_due() {
    let mut timers = Timers::new();
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut i = 0;
    while i < 2000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        timers.push(state % 1000, i);
        i += 1;
    }
    let mut popped = 0;
    let mut now = 0;
    while now <= 1000 {
        while timers.pop_due(now).is_some() {
            popped += 1;
        }
        if let Some(next) = timers.next() {
            assert!(next > now);
        }
        now += 37;
    }
    assert!(popped + timers.len() == 2000);
    while timers.pop_due(1000).is_some() {
        popped += 1;
    }
    assert!(popped == 2000);
}

// ---- The executor

#[test]
fn block_on_gives_the_output() {
    let (runtime, _) = runtime();
    assert!(runtime.block_on(async { 6 * 7 }) == 42);
    assert!(runtime.block_on(async { 1 }) == 1);
}

#[test]
fn a_spawned_task_runs() {
    let (runtime, handle) = runtime();
    let seen = Rc::new(Cell::new(0));
    let theirs = seen.clone();
    let task = handle.spawn(async move {
        theirs.set(7);
        "done"
    });
    assert!(seen.get() == 0);
    assert!(runtime.block_on(task) == "done");
    assert!(seen.get() == 7);
}

#[test]
fn joins_many_tasks() {
    let (runtime, handle) = runtime();
    let spawner = handle.clone();
    let total = runtime.block_on(async move {
        let mut tasks = Vec::new();
        let mut i = 0u64;
        while i < 1000 {
            let handle = spawner.clone();
            tasks.push(spawner.spawn(async move {
                handle.yield_now().await;
                i * 2
            }));
            i += 1;
        }
        let mut total = 0;
        for task in tasks {
            total += task.await;
        }
        total
    });
    assert!(total == 999 * 1000);
    assert!(handle.tasks() == 0);
}

#[test]
fn tasks_spawn_tasks() {
    let (runtime, handle) = runtime();
    let outer = handle.clone();
    let value = runtime.block_on(async move {
        let inner = outer.clone();
        outer
            .spawn(async move {
                let innermost = inner.clone();
                inner.spawn(async move { innermost.spawn(async { 5 }).await + 1 }).await + 1
            })
            .await
    });
    assert!(value == 7);
}

#[test]
fn a_dropped_handle_detaches_its_task() {
    let (runtime, handle) = runtime();
    let seen = Rc::new(Cell::new(false));
    let theirs = seen.clone();
    let sleeper = handle.clone();
    drop(handle.spawn(async move {
        sleeper.sleep(millis(5)).await;
        theirs.set(true);
    }));
    runtime.block_on(handle.sleep(millis(30)));
    assert!(seen.get());
}

#[test]
fn slots_of_ended_tasks_are_reused() {
    let (runtime, handle) = runtime();
    let spawner = handle.clone();
    runtime.block_on(async move {
        let mut round = 0;
        while round < 5000 {
            assert!(spawner.spawn(async move { round }).await == round);
            round += 1;
        }
    });
    assert!(handle.tasks() == 0);
}

#[test]
fn yielding_lets_others_run() {
    let (runtime, handle) = runtime();
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut tasks = Vec::new();
    let mut name = 0;
    while name < 3 {
        let log = log.clone();
        let handle = handle.clone();
        tasks.push(handle.clone().spawn(async move {
            let mut step = 0;
            while step < 3 {
                log.borrow_mut().push(name * 10 + step);
                handle.yield_now().await;
                step += 1;
            }
        }));
        name += 1;
    }
    runtime.block_on(async move {
        for task in tasks {
            task.await;
        }
    });
    assert!(*log.borrow() == [0, 10, 20, 1, 11, 21, 2, 12, 22]);
}

#[test]
fn a_task_that_never_stops_yielding_does_not_starve_timers() {
    let (runtime, handle) = runtime();
    let stop = Rc::new(Cell::new(false));
    let theirs = stop.clone();
    let spinner = handle.clone();
    let spins = handle.spawn(async move {
        let mut spins = 0u64;
        while !theirs.get() {
            spinner.yield_now().await;
            spins += 1;
        }
        spins
    });
    let sleeper = handle.clone();
    let spins = runtime.block_on(async move {
        sleeper.sleep(millis(20)).await;
        stop.set(true);
        spins.await
    });
    assert!(spins > 100);
}

#[test]
fn pending_tasks_are_dropped_with_the_runtime() {
    struct Flag(Rc<Cell<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let dropped = Rc::new(Cell::new(false));
    {
        let (runtime, handle) = runtime();
        let flag = Flag(dropped.clone());
        let sleeper = handle.clone();
        drop(handle.spawn(async move {
            sleeper.sleep(Duration::from_secs(3600)).await;
            drop(flag);
        }));
        runtime.block_on(handle.yield_now());
        assert!(!dropped.get());
    }
    assert!(dropped.get());
}

// ---- Time

#[test]
fn sleep_takes_at_least_its_time() {
    let (runtime, handle) = runtime();
    let started = Instant::now();
    runtime.block_on(handle.sleep(millis(30)));
    let taken = started.elapsed();
    assert!(taken >= millis(30));
    assert!(taken < millis(500));
}

#[test]
fn a_zero_sleep_is_ready_at_once() {
    let (runtime, handle) = runtime();
    let started = Instant::now();
    runtime.block_on(handle.sleep(millis(0)));
    assert!(started.elapsed() < millis(100));
}

#[test]
fn sleepers_wake_in_the_order_of_their_deadlines() {
    let (runtime, handle) = runtime();
    let log = Rc::new(RefCell::new(Vec::new()));
    let waits = [40u64, 10, 30, 20, 0, 25, 5];
    let mut tasks = Vec::new();
    let mut i = 0;
    while i < waits.len() {
        let log = log.clone();
        let sleeper = handle.clone();
        let wait = waits[i];
        tasks.push(handle.spawn(async move {
            sleeper.sleep(millis(wait)).await;
            log.borrow_mut().push(wait);
        }));
        i += 1;
    }
    runtime.block_on(async move {
        for task in tasks {
            task.await;
        }
    });
    assert!(*log.borrow() == [0, 5, 10, 20, 25, 30, 40]);
}

#[test]
fn a_thousand_sleepers_take_one_sleep() {
    let (runtime, handle) = runtime();
    let started = Instant::now();
    let spawner = handle.clone();
    let woken = runtime.block_on(async move {
        let mut tasks = Vec::new();
        let mut i = 0;
        while i < 1000 {
            let sleeper = spawner.clone();
            tasks.push(spawner.spawn(async move {
                sleeper.sleep(millis(20)).await;
                1
            }));
            i += 1;
        }
        let mut woken = 0;
        for task in tasks {
            woken += task.await;
        }
        woken
    });
    assert!(woken == 1000);
    assert!(started.elapsed() < millis(1000));
}

#[test]
fn a_timeout_gives_a_fast_output() {
    let (runtime, handle) = runtime();
    let sleeper = handle.clone();
    let output = runtime.block_on(handle.timeout(millis(500), async move {
        sleeper.sleep(millis(5)).await;
        9
    }));
    assert!(output == Some(9));
}

#[test]
fn a_timeout_cuts_a_slow_future_short() {
    struct Flag(Rc<Cell<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let (runtime, handle) = runtime();
    let dropped = Rc::new(Cell::new(false));
    let flag = Flag(dropped.clone());
    let sleeper = handle.clone();
    let started = Instant::now();
    let output = runtime.block_on(handle.timeout(millis(20), async move {
        sleeper.sleep(Duration::from_secs(3600)).await;
        drop(flag);
        9
    }));
    assert!(output.is_none());
    assert!(dropped.get());
    assert!(started.elapsed() >= millis(20) && started.elapsed() < millis(500));
}

// ---- Channels

#[test]
fn a_channel_keeps_order() {
    let (runtime, handle) = runtime();
    let (sender, receiver) = handle.channel();
    let yielder = handle.clone();
    drop(handle.spawn(async move {
        let mut i = 0;
        while i < 1000 {
            assert!(sender.send(i));
            if i % 7 == 0 {
                yielder.yield_now().await;
            }
            i += 1;
        }
    }));
    let count = runtime.block_on(async move {
        let mut expected = 0;
        while let Some(value) = receiver.receive().await {
            assert!(value == expected);
            expected += 1;
        }
        expected
    });
    assert!(count == 1000);
}

#[test]
fn a_channel_ends_when_every_sender_is_gone() {
    let (runtime, handle) = runtime();
    let (sender, receiver) = handle.channel::<u32>();
    let second = sender.clone();
    assert!(sender.send(1));
    drop(sender);
    assert!(second.send(2));
    let sleeper = handle.clone();
    drop(handle.spawn(async move {
        sleeper.sleep(millis(10)).await;
        drop(second);
    }));
    let values = runtime.block_on(async move {
        let mut values = Vec::new();
        while let Some(value) = receiver.receive().await {
            values.push(value);
        }
        values
    });
    assert!(values == [1, 2]);
}

#[test]
fn sending_to_a_dropped_receiver_fails() {
    let (_runtime, handle) = runtime();
    let (sender, receiver) = handle.channel();
    assert!(sender.send(1));
    assert!(receiver.try_receive() == Some(1));
    assert!(receiver.try_receive().is_none());
    drop(receiver);
    assert!(!sender.send(2));
}

#[test]
fn many_senders_reach_one_receiver() {
    let (runtime, handle) = runtime();
    let (sender, receiver) = handle.channel();
    let mut i = 0u64;
    while i < 50 {
        let sender = sender.clone();
        let sleeper = handle.clone();
        drop(handle.spawn(async move {
            sleeper.sleep(millis(i % 5)).await;
            sender.send(i);
        }));
        i += 1;
    }
    drop(sender);
    let total = runtime.block_on(async move {
        let mut total = 0;
        while let Some(value) = receiver.receive().await {
            total += value;
        }
        total
    });
    assert!(total == 49 * 50 / 2);
}

// ---- TCP

/// Echoes every connection until its peer finishes.
fn echo_server(handle: &Handle) -> u16 {
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    let spawner = handle.clone();
    drop(handle.spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok(stream) => stream,
                Err(_) => return,
            };
            drop(spawner.spawn(async move {
                let mut buffer = vec![0u8; 16 * 1024];
                loop {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(count) => {
                            if stream.write_all(&buffer[0..count]).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }));
        }
    }));
    port
}

#[test]
fn a_listener_reports_its_port() {
    let (_runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    assert!(listener.port() != 0);
}

#[test]
fn echoes_over_loopback() {
    let (runtime, handle) = runtime();
    let port = echo_server(&handle);
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        let mut round = 0u8;
        while round < 100 {
            let message = [round, round + 1, round + 2];
            assert!(stream.write_all(&message).await.is_ok());
            let mut answer = [0u8; 3];
            assert!(stream.read_exact(&mut answer).await == Ok(true));
            assert!(answer == message);
            round += 1;
        }
    });
}

#[test]
fn moves_megabytes_both_ways_at_once() {
    let (runtime, handle) = runtime();
    let port = echo_server(&handle);
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = Rc::new(match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        });
        let size = 8 * 1024 * 1024;
        let writer = stream.clone();
        // The writer fills the socket long before the reader starts, so both sides have to wait in turn.
        let sending = client.spawn(async move {
            let mut payload = vec![0u8; size];
            let mut i = 0;
            while i < size {
                payload[i] = (i * 31 % 251) as u8;
                i += 1;
            }
            writer.write_all(&payload).await.is_ok()
        });
        let mut buffer = vec![0u8; 64 * 1024];
        let mut received = 0;
        while received < size {
            let count = match stream.read(&mut buffer).await {
                Ok(count) => count,
                Err(_) => panic!("a read failed"),
            };
            assert!(count > 0);
            let mut i = 0;
            while i < count {
                assert!(buffer[i] == ((received + i) * 31 % 251) as u8);
                i += 1;
            }
            received += count;
        }
        assert!(sending.await);
    });
}

#[test]
fn serves_many_connections_at_once() {
    let (runtime, handle) = runtime();
    let port = echo_server(&handle);
    let client = handle.clone();
    let total = runtime.block_on(async move {
        let mut tasks = Vec::new();
        let mut number = 0u32;
        while number < 300 {
            let client = client.clone();
            tasks.push(client.clone().spawn(async move {
                let stream = match client.connect(LOCAL, port).await {
                    Ok(stream) => stream,
                    Err(_) => return 0,
                };
                let mut round = 0;
                while round < 20 {
                    let message = (number * 1000 + round).to_le_bytes();
                    if stream.write_all(&message).await.is_err() {
                        return 0;
                    }
                    let mut answer = [0u8; 4];
                    if stream.read_exact(&mut answer).await != Ok(true) || answer != message {
                        return 0;
                    }
                    client.yield_now().await;
                    round += 1;
                }
                1
            }));
            number += 1;
        }
        let mut total = 0;
        for task in tasks {
            total += task.await;
        }
        total
    });
    assert!(total == 300);
}

#[test]
fn a_closed_peer_reads_as_the_end() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    drop(handle.spawn(async move {
        if let Ok(stream) = listener.accept().await {
            let _ = stream.write_all(b"bye").await;
        }
    }));
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        let mut buffer = [0u8; 8];
        assert!(stream.read_exact(&mut buffer[0..3]).await == Ok(true));
        assert!(&buffer[0..3] == b"bye");
        assert!(stream.read(&mut buffer).await == Ok(0));
        assert!(stream.read_exact(&mut buffer).await == Ok(false));
    });
}

#[test]
fn connecting_to_a_closed_port_fails() {
    let (runtime, handle) = runtime();
    // A port that was just free is very likely still closed.
    let port = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener.port(),
        Err(_) => panic!("no listener"),
    };
    let client = handle.clone();
    let result = runtime.block_on(async move { client.connect(LOCAL, port).await.map(|_| ()) });
    assert!(result == Err(-111));
}

#[test]
fn a_port_in_use_is_refused() {
    let (_runtime, handle) = runtime();
    let first = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    assert!(handle.listen_on(LOCAL, first.port(), false).map(|_| ()) == Err(-98));
}

#[test]
fn a_read_can_time_out_and_be_tried_again() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    let sleeper = handle.clone();
    drop(handle.spawn(async move {
        if let Ok(stream) = listener.accept().await {
            sleeper.sleep(millis(60)).await;
            let _ = stream.write_all(b"late").await;
            sleeper.sleep(millis(200)).await;
        }
    }));
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        let mut buffer = [0u8; 4];
        assert!(client.timeout(millis(10), stream.read(&mut buffer)).await.is_none());
        assert!(client.timeout(millis(500), stream.read_exact(&mut buffer)).await == Some(Ok(true)));
        assert!(&buffer == b"late");
    });
}

#[test]
fn accepting_can_time_out() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let waiter = handle.clone();
    let got = runtime.block_on(async move { waiter.timeout(millis(15), listener.accept()).await.is_some() });
    assert!(!got);
}

#[test]
fn descriptors_are_reused_after_close() {
    let (runtime, handle) = runtime();
    let port = echo_server(&handle);
    let client = handle.clone();
    runtime.block_on(async move {
        let mut round = 0u32;
        while round < 2000 {
            let stream = match client.connect(LOCAL, port).await {
                Ok(stream) => stream,
                Err(_) => panic!("no connection"),
            };
            let message = round.to_le_bytes();
            assert!(stream.write_all(&message).await.is_ok());
            let mut answer = [0u8; 4];
            assert!(stream.read_exact(&mut answer).await == Ok(true));
            assert!(answer == message);
            round += 1;
        }
    });
}

// ---- Deadlines

#[test]
fn a_read_gives_up_at_its_deadline() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    let sleeper = handle.clone();
    drop(handle.spawn(async move {
        if let Ok(stream) = listener.accept().await {
            sleeper.sleep(millis(80)).await;
            let _ = stream.write_all(b"late").await;
            sleeper.sleep(millis(200)).await;
        }
    }));
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        let mut buffer = [0u8; 8];
        let deadline = client.deadline(millis(15));
        let started = Instant::now();
        assert!(stream.read_by(&mut buffer, &deadline).await == Err(crate::TIMED_OUT));
        assert!(started.elapsed() >= millis(15) && started.elapsed() < millis(70));
        assert!(deadline.has_passed());
        // Moved, the same deadline lets the read through.
        deadline.reset(millis(500));
        assert!(!deadline.has_passed());
        assert!(stream.read_by(&mut buffer, &deadline).await == Ok(4));
        assert!(&buffer[..4] == b"late");
    });
}

#[test]
fn a_deadline_that_is_moved_later_does_not_fire_early() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    let sleeper = handle.clone();
    drop(handle.spawn(async move {
        if let Ok(stream) = listener.accept().await {
            let mut round = 0;
            while round < 5 {
                sleeper.sleep(millis(12)).await;
                let _ = stream.write_all(b"x").await;
                round += 1;
            }
            sleeper.sleep(millis(300)).await;
        }
    }));
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        let mut buffer = [0u8; 8];
        let deadline = client.deadline(millis(30));
        let mut round = 0;
        // Each byte comes within the limit, though all of them take twice as long.
        while round < 5 {
            deadline.reset(millis(30));
            assert!(stream.read_by(&mut buffer, &deadline).await == Ok(1));
            round += 1;
        }
        deadline.reset(millis(20));
        assert!(stream.read_by(&mut buffer, &deadline).await == Err(crate::TIMED_OUT));
    });
}

#[test]
fn a_write_gives_up_at_its_deadline() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    let sleeper = handle.clone();
    // A peer that never reads.
    drop(handle.spawn(async move {
        if let Ok(_stream) = listener.accept().await {
            sleeper.sleep(millis(2000)).await;
        }
    }));
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        let bytes = vec![7u8; 64 * 1024 * 1024];
        let deadline = client.deadline(millis(40));
        assert!(stream.write_all_by(&bytes, &deadline).await == Err(crate::TIMED_OUT));
    });
}

#[test]
fn data_that_comes_with_the_end_is_not_lost() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    drop(handle.spawn(async move {
        if let Ok(stream) = listener.accept().await {
            let _ = stream.write_all(b"last words").await;
        }
    }));
    let client = handle.clone();
    runtime.block_on(async move {
        let stream = match client.connect(LOCAL, port).await {
            Ok(stream) => stream,
            Err(_) => panic!("no connection"),
        };
        // Both the bytes and the end are there before the first read.
        client.sleep(millis(30)).await;
        let mut buffer = [0u8; 64];
        let deadline = client.deadline(millis(500));
        assert!(stream.read_by(&mut buffer, &deadline).await == Ok(10));
        assert!(stream.read_by(&mut buffer, &deadline).await == Ok(0));
    });
}

// ---- Aborting

#[test]
fn an_aborted_task_is_dropped_where_it_stopped() {
    struct Flag(Rc<Cell<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let (runtime, handle) = runtime();
    let dropped = Rc::new(Cell::new(false));
    let reached = Rc::new(Cell::new(false));
    let flag = Flag(dropped.clone());
    let theirs = reached.clone();
    let sleeper = handle.clone();
    let task = handle.spawn(async move {
        let _flag = flag;
        sleeper.sleep(millis(20)).await;
        theirs.set(true);
    });
    let main = handle.clone();
    runtime.block_on(async move {
        main.sleep(millis(5)).await;
        assert!(main.tasks() == 1 && !dropped.get());
        task.abort();
        assert!(main.tasks() == 0 && dropped.get());
        // Its timer still fires, and wakes nobody.
        main.sleep(millis(40)).await;
        assert!(!reached.get());
        task.abort();
    });
}

#[test]
fn aborting_a_task_that_has_ended_spares_its_slot() {
    let (runtime, handle) = runtime();
    let main = handle.clone();
    runtime.block_on(async move {
        let first = main.spawn(async { 1 });
        main.yield_now().await;
        // The slot of the first task now belongs to the second.
        let sleeper = main.clone();
        let second = main.spawn(async move {
            sleeper.sleep(millis(10)).await;
            2
        });
        first.abort();
        assert!(second.await == 2);
    });
}

#[test]
fn aborting_an_accept_loop_closes_its_listener() {
    let (runtime, handle) = runtime();
    let listener = match handle.listen_on(LOCAL, 0, false) {
        Ok(listener) => listener,
        Err(_) => panic!("no listener"),
    };
    let port = listener.port();
    let accepting = handle.spawn(async move {
        loop {
            let _ = listener.accept().await;
        }
    });
    let client = handle.clone();
    runtime.block_on(async move {
        assert!(client.connect(LOCAL, port).await.is_ok());
        accepting.abort();
        assert!(client.connect(LOCAL, port).await.is_err());
    });
}

// ---- The semaphore

#[test]
fn a_semaphore_limits_how_many_run_at_once() {
    let (runtime, handle) = runtime();
    let semaphore = handle.semaphore(3);
    let running = Rc::new(Cell::new(0u32));
    let most = Rc::new(Cell::new(0u32));
    let mut tasks = Vec::new();
    let mut i = 0;
    while i < 20 {
        let semaphore = semaphore.clone();
        let running = running.clone();
        let most = most.clone();
        let sleeper = handle.clone();
        tasks.push(handle.spawn(async move {
            let _permit = semaphore.acquire().await;
            running.set(running.get() + 1);
            if running.get() > most.get() {
                most.set(running.get());
            }
            sleeper.sleep(millis(3)).await;
            running.set(running.get() - 1);
        }));
        i += 1;
    }
    runtime.block_on(async move {
        for task in tasks {
            task.await;
        }
    });
    assert!(most.get() == 3 && semaphore.available() == 3);
}

#[test]
fn a_semaphore_serves_in_the_order_of_arrival() {
    let (runtime, handle) = runtime();
    let semaphore = handle.semaphore(1);
    let order = Rc::new(RefCell::new(Vec::new()));
    let mut tasks = Vec::new();
    let mut i = 0;
    while i < 8 {
        let semaphore = semaphore.clone();
        let order = order.clone();
        let sleeper = handle.clone();
        tasks.push(handle.spawn(async move {
            let _permit = semaphore.acquire().await;
            order.borrow_mut().push(i);
            sleeper.yield_now().await;
        }));
        i += 1;
    }
    runtime.block_on(async move {
        for task in tasks {
            task.await;
        }
    });
    assert!(*order.borrow() == vec![0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn a_waiter_that_gives_up_does_not_hold_the_line() {
    let (runtime, handle) = runtime();
    let semaphore = handle.semaphore(1);
    let main = handle.clone();
    let got = Rc::new(Cell::new(false));
    let theirs = got.clone();
    runtime.block_on(async move {
        let permit = semaphore.acquire().await;
        // The first waiter gives up, and the second gets the permit.
        let impatient = semaphore.clone();
        let quitter = main.clone();
        let first = main.spawn(async move { quitter.timeout(millis(10), impatient.acquire()).await.is_some() });
        let patient = semaphore.clone();
        let second = main.spawn(async move {
            let _permit = patient.acquire().await;
            theirs.set(true);
        });
        main.sleep(millis(30)).await;
        assert!(!first.await);
        drop(permit);
        second.await;
        assert!(semaphore.available() == 1);
    });
    assert!(got.get());
}

// ---- The cryptography of TLS

fn hex(bytes: &[u8]) -> String {
    let digits = b"0123456789abcdef";
    let mut out = String::new();
    for byte in bytes {
        out.push(digits[(*byte >> 4) as usize] as char);
        out.push(digits[(*byte & 15) as usize] as char);
    }
    out
}

fn unhex<const N: usize>(text: &str) -> [u8; N] {
    let text = text.as_bytes();
    assert!(text.len() == N * 2);
    let mut out = [0u8; N];
    let mut i = 0;
    while i < N {
        let high = (text[i * 2] as char).to_digit(16).unwrap_or(0);
        let low = (text[i * 2 + 1] as char).to_digit(16).unwrap_or(0);
        out[i] = (high << 4 | low) as u8;
        i += 1;
    }
    out
}

#[test]
fn sha256_in_pieces() {
    use crate::cipher::{Sha256, sha256};
    assert!(hex(&sha256(b"abc")) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert!(hex(&sha256(b"")) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    let message = vec![b'a'; 200];
    let mut cut = 0;
    while cut <= 200 {
        let mut hash = Sha256::new();
        hash.update(&message[..cut]);
        // A fork hashes on its own.
        let fork = hash;
        hash.update(&message[cut..]);
        assert!(hash.finish() == sha256(&message));
        assert!(fork.finish() == sha256(&message[..cut]));
        cut += 13;
    }
}

#[test]
fn hkdf_of_rfc_5869() {
    use crate::cipher::{expand, extract};
    let salt: [u8; 13] = unhex("000102030405060708090a0b0c");
    let secret = extract(&salt, &[0x0b; 22]);
    assert!(hex(&secret) == "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
    let info: [u8; 10] = unhex("f0f1f2f3f4f5f6f7f8f9");
    assert!(hex(&expand(&secret, &info)) == "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf");
}

#[test]
fn x25519_of_rfc_7748() {
    use crate::cipher::{x25519, x25519_public};
    let alice: [u8; 32] = unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let bob: [u8; 32] = unhex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
    let alice_public = x25519_public(&alice);
    let bob_public = x25519_public(&bob);
    assert!(hex(&alice_public) == "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
    assert!(hex(&bob_public) == "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
    let shared = "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742";
    assert!(hex(&x25519(&alice, &bob_public)) == shared);
    assert!(hex(&x25519(&bob, &alice_public)) == shared);
    // The first test vector of the RFC, whose point has its top bit set.
    let scalar: [u8; 32] = unhex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
    let point: [u8; 32] = unhex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
    assert!(hex(&x25519(&scalar, &point)) == "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
    // A point of small order gives zeros, which a handshake must refuse.
    assert!(x25519(&alice, &[0u8; 32]) == [0u8; 32]);
}

#[test]
fn chacha20_poly1305_of_rfc_8439() {
    use crate::cipher::{open, seal};
    let key: [u8; 32] = unhex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    let nonce: [u8; 12] = unhex("070000004041424344454647");
    let aad: [u8; 12] = unhex("50515253c0c1c2c3c4c5c6c7");
    let text = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let mut data = text.to_vec();
    seal(&key, &nonce, &aad, &mut data);
    assert!(data.len() == text.len() + 16);
    assert!(hex(&data[..16]) == "d31a8d34648e60db7b86afbc53ef7ec2");
    assert!(hex(&data[text.len()..]) == "1ae10b594f09e26a7e902ecbd0600691");
    let sealed = data.clone();
    assert!(open(&key, &nonce, &aad, &mut data));
    assert!(data == text);

    // Anything changed fails the check, and leaves the data as it was.
    let mut i = 0;
    while i < sealed.len() {
        let mut damaged = sealed.clone();
        damaged[i] ^= 1;
        assert!(!open(&key, &nonce, &aad, &mut damaged));
        assert!(damaged.len() == sealed.len());
        i += 7;
    }
    let mut other = sealed.clone();
    assert!(!open(&key, &nonce, &aad[..11], &mut other));
    let mut short = sealed[..15].to_vec();
    assert!(!open(&key, &nonce, &aad, &mut short));
}

#[test]
fn seals_and_opens_every_length() {
    use crate::cipher::{open, seal};
    let key = [7u8; 32];
    let nonce = [9u8; 12];
    let mut length = 0;
    while length < 200 {
        let mut text = Vec::new();
        let mut i = 0;
        while i < length {
            text.push((i * 31 + length) as u8);
            i += 1;
        }
        let mut data = text.clone();
        seal(&key, &nonce, b"header", &mut data);
        assert!(open(&key, &nonce, b"header", &mut data));
        assert!(data == text);
        length += 1;
    }
}

#[test]
fn the_key_schedule_of_rfc_8448() {
    use crate::tls::{Schedule, finished};
    let shared: [u8; 32] = unhex("8bd4054fb55b9d63fdfbacf9f04b9f0d35e6d63f537563efd46272900f89492d");
    let hello_hash: [u8; 32] = unhex("860c06edc07858ee8e78f0e7428c58edd6b43f2ca3e6e95f02ed063cf0e1cad8");
    let schedule = Schedule::new(&shared, &hello_hash);
    assert!(hex(&schedule.client_handshake) == "b3eddb126e067f35a780b3abf45e2d8f3b1a950738f52e9600746a0e27a55a21");
    assert!(hex(&schedule.server_handshake) == "b67b7d690cc16c4e75e54213cb2d37b4e9c912bcded9105d42befd59d391ad38");
    let finished_hash: [u8; 32] = unhex("9608102a0f1ccc6db6250b7b7e417b1a000eaada3daae4777a7686c9ff83df13");
    let (client, server) = schedule.application(&finished_hash);
    assert!(hex(&client) == "9e40646ce79a7f9dc05af8889bce6552875afa0b06df0087f792ebb7c17504a5");
    assert!(hex(&server) == "a11af9f05531f856ad47116b45a950328204b4f44bfb6b3a4b4f1f3fcb631643");
    assert!(hex(&finished(&schedule.server_handshake, &finished_hash)) == "c5486af1426697c43c18dab6a79ef816a2188023ea743133b7e3b15a2c05c955");
}

#[test]
fn a_client_hello_is_well_formed() {
    use crate::tls::client_hello;
    let hello = client_hello(&[1; 32], &[2; 32], &[3; 32], Some("example.com"));
    assert!(hello[0] == 1);
    let length = (hello[1] as usize) << 16 | (hello[2] as usize) << 8 | hello[3] as usize;
    assert!(length == hello.len() - 4);
    // Version, random, session, one cipher suite, no compression.
    assert!(hello[4..6] == [3, 3] && hello[6..38] == [1; 32] && hello[38] == 32 && hello[39..71] == [2; 32]);
    assert!(hello[71..77] == [0, 2, 0x13, 0x03, 1, 0]);
    let extensions = (hello[77] as usize) << 8 | hello[78] as usize;
    assert!(extensions == hello.len() - 79);
    // Every extension's length adds up, and the name and the key are in them.
    let mut at = 79;
    let mut kinds = Vec::new();
    while at < hello.len() {
        kinds.push((hello[at] as usize) << 8 | hello[at + 1] as usize);
        at += 4 + ((hello[at + 2] as usize) << 8 | hello[at + 3] as usize);
    }
    assert!(at == hello.len());
    assert!(kinds == [0, 43, 10, 13, 51]);
    assert!(hello[88..99] == *b"example.com");
    assert!(hello[hello.len() - 32..] == [3; 32]);
    let without = client_hello(&[1; 32], &[2; 32], &[3; 32], None);
    assert!(without.len() == hello.len() - 20);
}

#[test]
fn a_server_hello_is_read_strictly() {
    use crate::tls::server_hello;
    let mut body = vec![3, 3];
    body.extend_from_slice(&[5; 32]);
    body.push(32);
    body.extend_from_slice(&[2; 32]);
    body.extend_from_slice(&[0x13, 0x03, 0]);
    body.extend_from_slice(&[0, 46, 0, 43, 0, 2, 3, 4, 0, 51, 0, 36, 0, 29, 0, 32]);
    body.extend_from_slice(&[8; 32]);
    assert!(server_hello(&body) == Some([8; 32]));

    // Every shorter body is refused, and none panics.
    let mut length = 0;
    while length < body.len() {
        assert!(server_hello(&body[..length]).is_none());
        length += 1;
    }
    // Another cipher suite, TLS 1.2, another group, compression.
    let mut other = body.clone();
    other[68] = 0x01;
    assert!(server_hello(&other).is_none());
    let mut other = body.clone();
    other[77] = 3;
    assert!(server_hello(&other).is_none());
    let mut other = body.clone();
    other[83] = 23;
    assert!(server_hello(&other).is_none());
    let mut other = body.clone();
    other[69] = 1;
    assert!(server_hello(&other).is_none());
    // A request to try again, which this client doesn't answer.
    let mut retry = body.clone();
    let marker: [u8; 32] = unhex("cf21ad74e59a6111be1d8c021e65b891c2a211167abb8c5e079e09e2c8a8339c");
    retry[2..34].copy_from_slice(&marker);
    assert!(server_hello(&retry).is_none());
}
