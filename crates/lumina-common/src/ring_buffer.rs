use std::collections::VecDeque;
use std::sync::Mutex;

/// Fixed-capacity bounded ring buffer for streaming decoded GPU frames.
/// Guarantees bounded RAM/VRAM and instant release via `clear()`.
pub struct FrameRingBuffer<T> {
    inner: Mutex<RingInner<T>>,
}

struct RingInner<T> {
    buf: VecDeque<T>,
    capacity: usize,
}

impl<T> FrameRingBuffer<T> {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            inner: Mutex::new(RingInner {
                buf: VecDeque::with_capacity(cap),
                capacity: cap,
            }),
        }
    }

    pub fn try_push(&self, item: T) -> Result<(), T> {
        let mut g = self.inner.lock().unwrap();
        if g.buf.len() >= g.capacity {
            return Err(item);
        }
        g.buf.push_back(item);
        Ok(())
    }

    pub fn try_pop(&self) -> Option<T> {
        let mut g = self.inner.lock().unwrap();
        g.buf.pop_front()
    }

    pub fn peek_front<R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let g = self.inner.lock().unwrap();
        g.buf.front().map(f)
    }

    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap();
        g.buf.clear();
    }

    pub fn resize_capacity(&self, new_cap: usize) {
        let mut g = self.inner.lock().unwrap();
        g.capacity = new_cap.max(1);
        while g.buf.len() > g.capacity {
            g.buf.pop_back();
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().buf.len()
    }

    pub fn capacity(&self) -> usize {
        self.inner.lock().unwrap().capacity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_push_pop_and_clear() {
        let rb = FrameRingBuffer::new(2);
        assert!(rb.try_push(1).is_ok());
        assert!(rb.try_push(2).is_ok());
        assert!(rb.try_push(3).is_err());
        assert_eq!(rb.try_pop(), Some(1));
        assert!(rb.try_push(3).is_ok());
        rb.clear();
        assert_eq!(rb.len(), 0);
    }
}
