pub const SCENE: &str = include_str!("../../../scenes/avenues.jsonl");

// Keep the pool rendezvous and the viewer replay on the same loaded flows.
pub fn loaded() -> String {
    SCENE.replace(
        r#""interval_ticks":24"#,
        r#""interval_ticks":24,"cargo":"crate","orders":[{"job":"pack","unit_ticks":30,"units":6}]"#,
    )
}
