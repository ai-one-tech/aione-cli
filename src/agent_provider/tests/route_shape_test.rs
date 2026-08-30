//! 路由形状回归测试。
//!
//! 历史背景：早期版本把 `POST refresh_agents` 注册到
//! `/api/agent-provider/agents/:id/refresh`，但 `refresh_agents` 本身
//! 的签名不带 `:id`（它的设计意图是「重扫全部 builtin agents」）。
//! 前端调的是 `/api/agent-provider/agents/refresh`，axum 把
//! `refresh` 解析成 `:id`，但那条路由只声明了 `delete`，于是返回 405
//! Method Not Allowed 而不是 200。
//!
//! 本测试直接读 `src/agent_provider/api.rs` 的源文本，断言 refresh
//! 路由的字面量就是 `/api/agent-provider/agents/refresh`（无 `:id`），
//! 把这个回归点钉死。属于「源码级契约」测试，重在死锁住设计意图，
//! 不是行为测试；不需要构造 AppState。

/// `include_str!` 在编译期把 api.rs 源文本吃进二进制，与运行期 IO /
/// 工作目录都无关——`cargo test` 跑到哪里都稳定。
fn read_api_source() -> &'static str {
    include_str!("../api.rs")
}

#[test]
fn refresh_endpoint_is_registered_without_id_param() {
    let src = read_api_source();

    assert!(
        src.contains("\"/api/agent-provider/agents/refresh\""),
        "expected refresh endpoint to be registered as \
         `/api/agent-provider/agents/refresh` (no :id) in src/agent_provider/api.rs; \
         current source did not contain that literal.\n--- api.rs ---\n{src}",
    );

    assert!(
        !src.contains("\"/api/agent-provider/agents/:id/refresh\""),
        "refresh endpoint must NOT carry a `:id` path param — \
         `refresh_agents` handler does not consume one and a `:id` segment \
         shoves `refresh` into the `:id` slot, returning 405 to the client. \
         See git history / comment in this test file.",
    );
}
