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
