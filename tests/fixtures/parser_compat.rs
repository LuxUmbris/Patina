#![allow(dead_code)]

use core::future::Future;

macro_rules! preserve_tokens {
    ($($tokens:tt)*) => { stringify!($($tokens)*) };
}

const TOKENS: &str = preserve_tokens!(fn ghost() -> r: bool {} newtype Stub = u32; ensure: false;);

pub trait Transform {
    type Output<'a>
    where
        Self: 'a;
    fn get(&self) -> Self::Output<'_>;
}

pub async fn apply<F>(f: F) -> u32
where
    F: Future<Output = u32>,
{
    let x = f.await;
    match x {
        n @ 0..=3 => n + 4,
        _ => x,
    }
}

pub fn r#gen(Input { ensure, .. }: Input) -> Option<Vec<Vec<u32>>> {
    let check = |x: u32| ensure && x > 0;
    let Some(n) = [1, 2].into_iter().find(|&n| check(n)) else {
        return None;
    };
    Some(vec![vec![n]])
}

pub struct Input {
    pub ensure: bool,
    pub requires: bool,
    pub newtype: bool,
}

unsafe extern "Rust" {
    fn link_target();
}
