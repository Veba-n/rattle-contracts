use rattle_contracts::prelude::*;

#[spec]
pub mod ring_spec {
    use rattle_contracts::prelude::*;

    #[spec_fn]
    pub fn within_capacity(len: usize, cap: usize) -> bool {
        len <= cap
    }

    #[spec_fn]
    pub fn sum_slice(values: &[u32]) -> u64 {
        let mut total = 0u64;
        for v in values {
            total += u64::from(*v);
        }
        total
    }
}

#[opaque]
pub mod ring {
    use super::ring_spec;
    use rattle_contracts::prelude::*;

    #[opaque]
    #[derive(Debug)]
    #[invariant(self.len <= self.cap && self.buf.len() == self.cap)]
    pub struct RingBuffer {
        buf: Vec<u32>,
        head: usize,
        len: usize,
        cap: usize,
    }

    #[invariant]
    impl RingBuffer {
        #[contract(
            requires(cap > 0, "capacity must be non-zero"),
            ensures(ret.cap == cap && ret.len == 0 && ret.buf.len() == cap),
        )]
        pub fn with_capacity(cap: usize) -> Self {
            Self {
                buf: vec![0; cap],
                head: 0,
                len: 0,
                cap,
            }
        }

        #[contract(
            ensures(ret => self.len == old(self.len) + 1 && self.buf[(self.head + old(self.len)) % self.cap] == value),
            ensures(!ret => self.len == old(self.len)),
            spec(ring_spec::within_capacity),
        )]
        pub fn push(&mut self, value: u32) -> bool {
            if self.len == self.cap {
                return false;
            }
            let tail = (self.head + self.len) % self.cap;
            self.buf[tail] = value;
            self.len += 1;
            true
        }

        #[contract(
            ensures(ret.is_some() => self.len + 1 == old(self.len)),
            ensures(ret.is_none() => self.len == 0 && old(self.len) == 0),
        )]
        pub fn pop(&mut self) -> Option<u32> {
            if self.len == 0 {
                return None;
            }
            let val = self.buf[self.head];
            self.head = (self.head + 1) % self.cap;
            self.len -= 1;
            Some(val)
        }

        #[ensures(ring_spec::within_capacity(ret, self.cap))]
        pub fn len(&self) -> usize {
            self.len
        }

        #[ensures(ret == (self.len == 0))]
        pub fn is_empty(&self) -> bool {
            self.len == 0
        }

        #[ensures(ret == ring_spec::sum_slice(&self.buf))]
        pub fn raw_backing_sum(&self) -> u64 {
            let mut idx = 0usize;
            let mut acc = 0u64;
            #[loop_invariant(idx <= self.buf.len())]
            while idx < self.buf.len() {
                acc += u64::from(self.buf[idx]);
                idx += 1;
            }
            acc
        }
    }
}

fn main() {
    let mut rb = ring::RingBuffer::with_capacity(2);
    assert!(rb.push(10));
    assert!(rb.push(20));
    assert!(!rb.push(30));
    assert_eq!(rb.raw_backing_sum(), 30);
    assert_eq!(rb.pop(), Some(10));
    assert_eq!(rb.pop(), Some(20));
    assert!(rb.is_empty());
}
