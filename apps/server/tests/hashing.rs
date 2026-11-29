//! Password hashing stays bounded when clients give up their requests
//! half way: a turn at hashing is held until the hashing ends, not until
//! the request goes away. (Its own test binary: it watches a count of
//! hashes running in the whole process.)
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    missing_docs
)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use common::{login, start};
use mocky_mail_server::passwords;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_given_up_mid_hash_dont_free_their_turn() {
    let server = Arc::new(start("hashing", |c| {
        c.hashing_permits = 2;
        // Slow enough that hashes overlap the requests given up.
        c.argon2_kib = 8 * 1024;
    }));
    let most = Arc::new(AtomicUsize::new(0));
    let watching = Arc::new(AtomicBool::new(true));
    let watcher = {
        let (most, watching) = (Arc::clone(&most), Arc::clone(&watching));
        tokio::spawn(async move {
            while watching.load(Ordering::SeqCst) {
                most.fetch_max(passwords::running(), Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
    };
    // Waves of sign-ins, each given up almost at once (a client that
    // disconnects), for addresses with no account (the dummy hash).
    for wave in 0..4 {
        let tries: Vec<_> = (0..4)
            .map(|n| {
                let server = Arc::clone(&server);
                tokio::spawn(async move {
                    let email = format!("nobody{wave}-{n}@example.com");
                    let _ = tokio::time::timeout(
                        Duration::from_millis(5),
                        login(&server, &email, "a guess at it"),
                    )
                    .await;
                })
            })
            .collect();
        for one in tries {
            one.await.unwrap();
        }
    }
    // Let the hashes still running finish.
    for _ in 0..500 {
        if passwords::running() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    watching.store(false, Ordering::SeqCst);
    watcher.await.unwrap();
    let most = most.load(Ordering::SeqCst);
    assert!(most >= 1, "no hashing was seen");
    assert!(most <= 2, "{most} hashes ran at once with two turns");
}
