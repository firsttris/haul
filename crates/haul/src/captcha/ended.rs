//! Questions that no longer wait, so that a late answer is told why nobody wants it.

use std::collections::VecDeque;

use super::same;

/// How many ended questions are remembered.
const KEPT: usize = 100;

/// Why an answer was not taken.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Refused {
    /// Answered before, for example in another tab.
    Solved,
    /// Nobody waits for it any more: its time ran out, or it was cancelled.
    Expired,
    /// Empty, or not an answer to this question.
    Invalid,
    /// No such question, or the wrong secret; which of the two is not told.
    Unknown,
}

struct Question {
    id: String,
    secret: String,
    how: Refused,
}

/// The last questions that ended, oldest first.
#[derive(Default)]
pub struct Ended(VecDeque<Question>);

impl Ended {
    pub fn add(&mut self, id: &str, secret: &str, how: Refused) {
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0.push_back(Question {
            id: id.into(),
            secret: secret.into(),
            how,
        });
    }

    /// How the question ended; `Unknown` without its secret.
    pub fn why(&self, id: &str, secret: &str) -> Refused {
        self.0
            .iter()
            .find(|q| q.id == id && same(q.secret.as_bytes(), secret.as_bytes()))
            .map_or(Refused::Unknown, |q| q.how)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::{Asker, CaptchaView, Captchas};
    use super::*;
    use crate::events::Events;

    /// A password question, the simplest kind, and the task that waits for its answer.
    async fn waiting(
        c: &Arc<Captchas>,
    ) -> (CaptchaView, tokio::task::JoinHandle<Result<String, String>>) {
        let asker = Asker {
            captchas: c.clone(),
            plugin_id: "fk".into(),
            plugin_name: "Filekeeper".into(),
            link: None,
            name: None,
            password: None,
            holds: Default::default(),
        };
        let wait = tokio::spawn(async move { asker.captchas.ask_password(&asker, false).await });
        loop {
            if let Some(view) = c.list().pop() {
                return (view, wait);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_second_answer_hears_that_it_is_solved() {
        let c = Arc::new(Captchas::new(Events::new()));
        let (q, wait) = waiting(&c).await;
        assert_eq!(c.answer(&q.id, &q.secret, "A"), Ok(()));
        assert_eq!(c.answer(&q.id, &q.secret, "B"), Err(Refused::Solved));
        assert_eq!(wait.await.unwrap(), Ok("A".into()));
        assert_eq!(c.answer(&q.id, &q.secret, "B"), Err(Refused::Solved));
    }

    #[tokio::test]
    async fn cancelled_and_paused_questions_are_over() {
        let c = Arc::new(Captchas::new(Events::new()));
        let (q, wait) = waiting(&c).await;
        assert!(c.cancel(&q.id));
        assert_eq!(c.answer(&q.id, &q.secret, "A"), Err(Refused::Expired));
        assert_eq!(wait.await.unwrap(), Err("cancelled".into()));

        // The wait ends the same way when its time runs out.
        let (q, wait) = waiting(&c).await;
        wait.abort();
        let _ = wait.await;
        assert_eq!(c.answer(&q.id, &q.secret, "A"), Err(Refused::Expired));
    }

    #[tokio::test]
    async fn nothing_is_told_without_the_secret() {
        let c = Arc::new(Captchas::new(Events::new()));
        let (q, _wait) = waiting(&c).await;
        assert_eq!(c.answer(&q.id, "wrong", "A"), Err(Refused::Unknown));
        assert_eq!(c.answer(&q.id, &q.secret, ""), Err(Refused::Invalid));
        assert_eq!(c.answer(&q.id, &q.secret, "A"), Ok(()));
        assert_eq!(c.answer(&q.id, "wrong", "A"), Err(Refused::Unknown));
    }

    #[test]
    fn only_the_last_ones_are_remembered() {
        let mut ended = Ended::default();
        for n in 0..=KEPT {
            ended.add(&n.to_string(), "s", Refused::Solved);
        }
        assert_eq!(ended.0.len(), KEPT);
        assert_eq!(ended.why("0", "s"), Refused::Unknown);
        assert_eq!(ended.why("1", "s"), Refused::Solved);
    }
}
