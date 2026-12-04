//! O gancho de panic grava um relatório do processo do navegador.
//! Fica em um teste de integração (processo próprio): o gancho é global.

use arara_core::{CrashKind, CrashStore};

#[test]
fn panic_writes_browser_report() {
    let dir = tempfile::tempdir().unwrap();
    let store = CrashStore::new(dir.path().join("crashes"));
    arara_core::crash::install_panic_hook(store.clone());
    let result = std::thread::Builder::new()
        .name("teste".into())
        .spawn(|| panic!("falha proposital"))
        .unwrap()
        .join();
    assert!(result.is_err());
    let reports = store.list();
    assert_eq!(reports.len(), 1);
    let r = &reports[0];
    assert_eq!(r.kind, CrashKind::Browser);
    assert!(
        r.reason.contains("thread 'teste'") && r.reason.contains("falha proposital"),
        "{}",
        r.reason
    );
    assert!(r.backtrace.as_deref().is_some_and(|b| !b.is_empty()));
    assert!(!r.during_shutdown);

    // Depois de marcar o fechamento, os relatórios saem sinalizados.
    arara_core::crash::mark_shutdown();
    let _ = std::thread::spawn(|| panic!("ao fechar")).join();
    let reports = store.list();
    assert_eq!(reports.len(), 2);
    assert!(
        reports
            .iter()
            .any(|r| r.during_shutdown && r.reason.contains("ao fechar"))
    );
}
