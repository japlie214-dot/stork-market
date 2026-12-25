use rb_core::{Model, layout::*};

#[test]
fn every_layout_has_its_charts_once() {
    for (n, kinds) in LAYOUT_KINDS.iter().enumerate() {
        for &(id, _) in kinds.iter() {
            fn charts(s: &Split, out: &mut Vec<usize>) {
                if s.kids.is_empty() {
                    out.push(s.chart);
                }
                s.kids.iter().for_each(|k| charts(k, out));
            }
            let (root, count) = layout_of(id);
            let mut got = Vec::new();
            charts(&root, &mut got);
            got.sort();
            assert_eq!((count, got), (n + 1, (0..=n).collect()), "{id}");
        }
    }
    assert_eq!(layout_of("nonsense").1, 1);
}

#[test]
fn saved_layouts_can_be_overwritten_restored_and_opened_in_a_new_tab() {
    let mut m = Model::test();
    m.set_layout("3s");
    m.set.sync.crosshair = true;
    m.save_workspace("  Research  ");
    assert_eq!(m.set.workspaces[0].charts.len(), 3);
    m.set_layout("s");
    m.restore_workspace("Research", false);
    assert_eq!((m.tabs.len(), m.shown_cells()), (1, 3));
    assert!(m.set.sync.crosshair);
    m.restore_workspace("Research", true);
    assert_eq!((m.tabs.len(), m.tab_index(), m.shown_cells()), (2, 1, 3));
    m.set_layout("s");
    m.save_workspace("Research");
    assert_eq!(m.set.workspaces.len(), 1);
    assert_eq!(m.set.workspaces[0].charts.len(), 1);
    m.delete_workspace("Research");
    assert!(m.set.workspaces.is_empty());
    assert!(m.set.workspace.is_empty());
}

#[test]
fn layouts_and_tabs() {
    let mut m = Model::test();
    m.set_layout("3s");
    assert_eq!(m.shown_cells(), 3);
    m.set_layout("s");
    assert_eq!((m.shown_cells(), m.cells().len(), m.set.layout.as_str()), (1, 3, ""));
    m.tab_add();
    m.choose("ETHUSDT");
    assert_eq!(m.tab_symbols(), ["BTCUSDT", "ETHUSDT"]);
    m.move_tab(1, 0);
    assert_eq!((m.tab_index(), m.tab_symbol(0)), (0, "ETHUSDT".to_string()));
    m.close_tab(0);
    assert_eq!((m.tabs.len(), m.tab_index(), m.tab_symbol(0)), (1, 0, "BTCUSDT".to_string()));
}
