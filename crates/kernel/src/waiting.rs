//! Messages sent while an agent works. The running turn may take only
//! steering. Whatever is left when it ends starts the next turn, steering
//! first, so each message leaves once unless the user discards them.
use std::collections::VecDeque;

pub struct Waiting<T> {
    steering: VecDeque<T>,
    queued: VecDeque<T>,
}

impl<T> Default for Waiting<T> {
    fn default() -> Self {
        Self {
            steering: VecDeque::new(),
            queued: VecDeque::new(),
        }
    }
}

impl<T> Waiting<T> {
    pub fn steer(&mut self, message: T) {
        self.steering.push_back(message);
    }
    pub fn queue(&mut self, message: T) {
        self.queued.push_back(message);
    }
    /// The next message for the running turn.
    pub fn join(&mut self) -> Option<T> {
        self.steering.pop_front()
    }
    /// The message that starts the next turn.
    pub fn start(&mut self) -> Option<T> {
        self.join().or_else(|| self.queued.pop_front())
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// Steering and queued messages, in that order.
    pub fn counts(&self) -> (usize, usize) {
        (self.steering.len(), self.queued.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_takes_steering_and_the_next_one_starts_with_what_is_left() {
        let mut waiting = Waiting::default();
        waiting.queue(1);
        waiting.steer(2);
        waiting.steer(3);
        assert_eq!(waiting.join(), Some(2));
        assert_eq!(waiting.counts(), (1, 1));
        assert_eq!([waiting.start(), waiting.join()], [Some(3), None]);
        assert_eq!([waiting.start(), waiting.start()], [Some(1), None]);
        waiting.steer(4);
        waiting.clear();
        assert_eq!(waiting.start(), None);
    }
}
