use super::*;

// Only inactive results are parked here. Moving the grid state keeps its
// scroll handles, filter input and page intact without cloning any row data.
#[derive(Default)]
pub struct ResultView {
    pub data: Output,
    error: String,
    error_sql: String,
    messages: bool,
    selected: Option<(usize, usize)>,
    inspect: bool,
    hidden: HashSet<usize>,
    scroll: UniformListScrollHandle,
    horizontal: ScrollHandle,
    filter: Option<grid::GridFilter>,
}
impl Tab {
    pub(super) fn install_results(&mut self, previous: Vec<Output>) {
        self.result_index = previous.len();
        self.results = previous
            .into_iter()
            .map(|data| ResultView {
                messages: data.cols.is_empty(),
                data,
                ..Default::default()
            })
            .collect();
        if !self.results.is_empty() {
            self.results.push(ResultView::default());
        }
    }
    fn swap_grid(&mut self, i: usize) {
        let parked = &mut self.results[i];
        macro_rules! swap {
            ($($k:ident),*) => {$(std::mem::swap(&mut self.$k,&mut parked.$k);)*};
        }
        swap!(
            data, error, error_sql, messages, selected, inspect, hidden, scroll, horizontal, filter
        );
    }
    pub(super) fn choose_result(&mut self, i: usize) {
        if i >= self.results.len() || i == self.result_index {
            return;
        }
        self.swap_grid(self.result_index);
        self.swap_grid(i);
        self.result_index = i;
        self.stale = false;
    }
}
impl Workspace {
    pub(super) fn result_tabs(&self, cx: &Cx) -> impl IntoElement {
        let t = self.tab();
        let p = self.theme;
        let mut tabs = row()
            .flex_none()
            .id(("result-sets", t.id))
            .h(px(30.))
            .px(px(10.))
            .gap(px(4.))
            .bg(p.strip)
            .border_b_1()
            .border_color(p.grid)
            .overflow_x_scroll();
        for (i, slot) in t.results.iter().enumerate() {
            let current = t.result_index == i;
            let (data, failed) = if current {
                (&t.data, !t.error.is_empty())
            } else {
                (&slot.data, !slot.error.is_empty())
            };
            let (symbol, label) = if failed {
                ("circle-exclamation-point", format!("Error {}", i + 1))
            } else if data.cols.is_empty() {
                ("text-align-start", format!("Message {}", i + 1))
            } else {
                ("table-2", format!("Result {} · {}", i + 1, data.total))
            };
            tabs = tabs.child(
                btn(p, symbol, &label, SelectResult(i), cx)
                    .id(("result-tab", i))
                    .debug_selector(|| format!("result-tab-{i}"))
                    .h(px(24.))
                    .text_size(px(12.))
                    .text_color(if current { p.blue } else { p.dim })
                    .when(current, |b| b.bg(p.selected)),
            );
        }
        tabs
    }
}
