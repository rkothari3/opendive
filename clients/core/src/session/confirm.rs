use super::*;

impl<T: Transport> Client<T> {
    pub fn reply_confirm(&mut self, id: &str, approved: bool) -> Result<(), String> {
        self.poll_user()?;
        self.expire_confirms()?;
        let Some(i) = self.confirms.iter().position(|c| c.0 == id) else {
            return Ok(());
        };
        self.confirms.remove(i);
        self.moves_ignored_until = Some(Instant::now() + CONFIRM_GRACE);
        self.close_confirm(id.to_string(), approved)
    }

    pub(super) fn expire_confirms(&mut self) -> Result<(), String> {
        let now = Instant::now();
        while let Some(i) = self.confirms.iter().position(|c| c.1 <= now) {
            let (id, _) = self.confirms.remove(i);
            self.close_confirm(id, false)?;
        }
        Ok(())
    }

    fn close_confirm(&mut self, confirm_id: String, approved: bool) -> Result<(), String> {
        self.refocus = true;
        self.tell(UiEvent::ConfirmClosed { id: confirm_id.clone() });
        self.send(ev::CONFIRM_REPLY, &ConfirmReply { confirm_id, approved })
    }

    pub(super) fn close_confirms(&mut self) {
        for (id, _) in std::mem::take(&mut self.confirms) {
            self.tell(UiEvent::ConfirmClosed { id });
        }
    }
}
