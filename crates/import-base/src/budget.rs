//! How many of something a decoder may still keep.

/// At most `max` of `what`. A decoder takes from the budget before it
/// keeps what it read, so no input makes a table larger than its bound
/// (charter principle 4). The message is the same wherever a budget
/// runs out: `more than MAX WHAT`.
pub struct Budget {
    left: usize,
    max: usize,
    what: &'static str,
}

impl Budget {
    pub fn new(max: usize, what: &'static str) -> Self {
        let left = max;
        Self { left, max, what }
    }

    /// Take `count` more. The error is the message, to which a decoder
    /// that knows where it stands adds the place.
    #[inline]
    pub fn take(&mut self, count: usize) -> Result<(), String> {
        match self.left.checked_sub(count) {
            Some(left) => {
                self.left = left;
                Ok(())
            }
            None => Err(self.exceeded()),
        }
    }

    /// How many were taken so far.
    #[inline]
    pub fn taken(&self) -> usize {
        self.max - self.left
    }

    /// Start again with nothing taken.
    pub fn refill(&mut self) {
        self.left = self.max;
    }

    /// What `take` says when there is no room.
    pub fn exceeded(&self) -> String {
        format!("more than {} {}", self.max, self.what)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_gives_what_it_has_and_then_names_its_bound() {
        let mut budget = Budget::new(3, "things");
        assert_eq!(budget.take(2), Ok(()));
        assert_eq!(budget.take(2), Err("more than 3 things".into()));
        // what was refused was not taken.
        assert_eq!(budget.taken(), 2);
        assert_eq!(budget.take(1), Ok(()));
        assert_eq!(budget.take(0), Ok(()));
        assert_eq!(budget.take(1), Err("more than 3 things".into()));
        budget.refill();
        assert_eq!((budget.taken(), budget.take(3)), (0, Ok(())));
        assert_eq!(budget.take(usize::MAX), Err("more than 3 things".into()));
    }
}
