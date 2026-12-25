use crate::ui::tab::ChzTab;
use chryzantema_proto::ModelContext;

pub struct ModelSession {
    pub tabs: Vec<ChzTab>,
    pub current_tab: usize,
    pub supported_reasoning_efforts: Vec<String>,
    pub model_context: ModelContext,
}

impl ModelSession {
    pub fn new(
        model_context: ModelContext,
        supported_reasoning_efforts: Option<Vec<String>>,
    ) -> Self {
        let supported_reasoning_efforts = match supported_reasoning_efforts {
            Some(efforts) if !efforts.is_empty() => efforts,
            _ => vec!["none".to_string()],
        };
        Self {
            tabs: Vec::new(),
            current_tab: 0,
            model_context,
            supported_reasoning_efforts,
        }
    }

    pub fn current_tab_ref(&self) -> Option<&ChzTab> {
        self.tabs.get(self.current_tab)
    }

    pub fn current_tab_mut(&mut self) -> Option<&mut ChzTab> {
        self.tabs.get_mut(self.current_tab)
    }

    pub fn push_tab(&mut self, tab: ChzTab) {
        self.tabs.push(tab);
        self.current_tab = self.tabs.len() - 1;
    }

    pub fn remove_tab(&mut self, index: usize) -> Option<ChzTab> {
        if index >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.current_tab = 0;
        } else if self.current_tab >= self.tabs.len() {
            self.current_tab = self.tabs.len() - 1;
        }
        Some(removed)
    }

    pub fn has_dirty_tabs(&self) -> bool {
        self.tabs.iter().any(|t| t.dirty && !t.messages.is_empty())
    }
}
