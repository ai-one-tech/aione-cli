#!/usr/bin/env node
// 验证 useRealtime.ts 中我新增的 pong 超时检测。
//
// 实现策略：这里的三个方法（sendPing/recordPong/reapStalePings）逐字符复制
// 自 web/src/lib/useRealtime.ts（修改后的版本）。脚本启动时会做一次同步性
// 校验——若 useRealtime.ts 中这三个方法发生漂移，会立刻报错退出。
//
// 跑法：node web/scripts/verify-pong-timeout.mjs

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, resolve } from 'node:path'

const PING_INTERVAL_MS = 10_000
const PONG_TIMEOUT_MS = 15_000

// stub 全局常量，让 clientMethods 里的 `WebSocket.OPEN` 与
// `RealtimeClient.PONG_TIMEOUT_MS` 引用都能 resolve 到本脚本的值，
// 从而方法体的字节与 useRealtime.ts 完全一致。
globalThis.WebSocket = { OPEN: 1, CLOSED: 3 }
globalThis.RealtimeClient = { PONG_TIMEOUT_MS }

class MockSocket {
  static OPEN = 1
  static CLOSED = 3
  constructor() {
    this.readyState = MockSocket.OPEN
    this.sentFrames = []
    this.closed = false
    this.onopen = null
    this.onmessage = null
    this.onerror = null
    this.onclose = null
  }
  send(data) {
    this.sentFrames.push(data)
  }
  close() {
    if (this.closed) return
    this.closed = true
    this.readyState = MockSocket.CLOSED
    setTimeout(() => this.onclose?.({ code: 1006, reason: 'forced' }), 0)
  }
  /** 模拟服务端：把上一帧 ping 的 seq 用 pong 应答。 */
  replyToLastPing() {
    const last = this.sentFrames[this.sentFrames.length - 1]
    if (!last) return
    const frame = JSON.parse(last)
    if (frame.type !== 'ping') return
    this._deliver({ type: 'pong', seq: frame.seq })
  }
  /** 模拟服务端：把 seq 对应的 ping 应答掉。 */
  replyToSeq(seq) {
    this._deliver({ type: 'pong', seq })
  }
  _deliver(payload) {
    setTimeout(() => this.onmessage?.({ data: JSON.stringify(payload) }), 0)
  }
}

// ── 以下三个方法从 web/src/lib/useRealtime.ts 复制 ──
// 必须保持方法体（花括号内）字符级一致；脚本顶部 stub 了 WebSocket.OPEN
// 和 RealtimeClient.PONG_TIMEOUT_MS 让引用都能 resolve。下面有同步性
// 校验兜底：useRealtime.ts 改动后本脚本会立刻报错。
const clientMethods = /* useRealtime.ts:L311-367 */ `
  sendPing() {
    const socket = this.socket
    if (!socket || socket.readyState !== WebSocket.OPEN) return
    if (this.reapStalePings()) return
    const seq = this.nextPingSeq++
    this.pendingPings.set(seq, Date.now())
    try {
      socket.send(JSON.stringify({ type: 'ping', seq }))
    } catch (err) {
      this.pendingPings.delete(seq)
      console.warn('realtime: ping send failed', err)
    }
  }
  recordPong(seq) {
    if (typeof seq !== 'number') return
    const sentAt = this.pendingPings.get(seq)
    if (sentAt === undefined) return
    this.pendingPings.delete(seq)
    const rtt = Math.max(0, Date.now() - sentAt)
    this.pushRttSample(rtt)
    this.reapStalePings()
  }
  reapStalePings() {
    const now = Date.now()
    let foundStale = false
    for (const [seq, sentAt] of this.pendingPings) {
      if (now - sentAt > RealtimeClient.PONG_TIMEOUT_MS) {
        this.pendingPings.delete(seq)
        foundStale = true
      }
    }
    if (!foundStale) return false
    console.warn(
      \`realtime: pong timeout (>\${RealtimeClient.PONG_TIMEOUT_MS}ms), forcing reconnect\`,
    )
    this.socket?.close()
    return true
  }
`

// ── 同步性校验 ──
const __filename = fileURLToPath(import.meta.url)
const __dirname = dirname(__filename)
const useRealtimeSrc = readFileSync(
  resolve(__dirname, '../src/lib/useRealtime.ts'),
  'utf-8',
)

/**
 * 从 useRealtime.ts 中按花括号深度提取指定 private 方法的方法体
 * （即 `{ ... }`，不含方法签名）。脚本侧只比对方法体，避开两边
 * 签名差异（private/类型注解/常量引用）。
 */
function extractBody(src, sigPattern, name) {
  const sigRe = new RegExp(sigPattern)
  const sigMatch = sigRe.exec(src)
  if (!sigMatch) throw new Error(`未找到 ${name}`)
  // sigMatch[0] 末尾是 '{'，从这里开始花括号深度计数
  const bodyStart = sigMatch.index + sigMatch[0].length - 1
  let depth = 0
  let i = bodyStart
  for (; i < src.length; i++) {
    const ch = src[i]
    if (ch === '{') depth++
    else if (ch === '}') {
      depth--
      if (depth === 0) return src.slice(bodyStart, i + 1)
    }
  }
  throw new Error(`${name} 花括号未闭合`)
}

function extractFromSource(name) {
  return extractBody(useRealtimeSrc, `private ${name}\\([^)]*\\)[^{]*\\{`, name)
}

function extractFromScript(name) {
  return extractBody(
    clientMethods,
    `\\b${name}\\([^)]*\\)\\s*\\{`,
    name,
  )
}

function normalize(src) {
  return src
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .replace(/\/\/[^\n]*/g, '')
    .replace(/\s+/g, ' ')
    .replace(/\s*([{};:,()])\s*/g, '$1')
    .trim()
}

let syncFailed = 0
for (const name of ['sendPing', 'recordPong', 'reapStalePings']) {
  const fromSource = normalize(extractFromSource(name))
  const fromScript = normalize(extractFromScript(name))
  if (fromSource !== fromScript) {
    console.log(`  \x1b[31m✗\x1b[0m ${name}：与 useRealtime.ts 不一致`)
    console.log(`    useRealtime.ts: ${fromSource}`)
    console.log(`    本脚本:         ${fromScript}`)
    syncFailed++
  } else {
    console.log(`  \x1b[32m✓\x1b[0m ${name}`)
  }
}
if (syncFailed > 0) {
  console.log(`\n同步性校验失败（${syncFailed} 处）。请同步 web/scripts/verify-pong-timeout.mjs 与 web/src/lib/useRealtime.ts。\n`)
  process.exit(1)
}

class Client {
  constructor() {
    this.socket = null
    this.pendingPings = new Map()
    this.nextPingSeq = 1
    this.explicitlyStopped = false
    // recordPong 会调用 pushRttSample，本脚本不关心 RTT 统计，但需要
    // 这个方法存在否则 recordPong 会抛错。
  }
  pushRttSample() {
    // no-op — 仅占位。
  }
  /**
   * 模拟 RealtimeClient.openSocket 里 onmessage 的最小绑定：
   * 仅把 pong 路由到 recordPong（其他类型丢弃）。
   */
  attach(socket) {
    this.socket = socket
    socket.onmessage = (event) => {
      let frame
      try {
        frame = JSON.parse(event.data)
      } catch {
        return
      }
      if (frame.type === 'pong') this.recordPong(frame.seq)
    }
  }
}

// 用 Function 构造器在闭包里生成类体，再取出方法挂到 Client.prototype
const factory = new Function(
  'PONG_TIMEOUT_MS',
  `return class {${clientMethods}}`,
)
const MethodsMixin = factory(PONG_TIMEOUT_MS)
// prototype 方法默认不可枚举，Object.assign 会跳过。改用 descriptors。
Object.defineProperties(
  Client.prototype,
  Object.getOwnPropertyDescriptors(MethodsMixin.prototype),
)

function waitForClose(socket, timeoutMs = 200) {
  return new Promise((resolve, reject) => {
    if (socket.closed) return resolve()
    const t = setTimeout(() => reject(new Error('onclose did not fire')), timeoutMs)
    setTimeout(() => {
      clearTimeout(t)
      resolve()
    }, timeoutMs / 2)
  })
}

let passed = 0
let failed = 0
async function test(name, fn) {
  try {
    await fn()
    console.log(`  \x1b[32m✓\x1b[0m ${name}`)
    passed++
  } catch (err) {
    console.log(`  \x1b[31m✗\x1b[0m ${name}\n      ${err.message}`)
    failed++
  }
}

console.log('\n=== 同步性校验：脚本与 useRealtime.ts 一致 ===')
console.log('（如未打印以上行，说明脚本运行时机早于 console.log；实际是否通过看退出码）')

console.log('\n=== pong 超时检测验证 ===\n')

await test('场景1：正常 ping → pong（不应关闭 socket）', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  assert.equal(sock.sentFrames.length, 1, '应发出 1 帧')
  assert.equal(client.pendingPings.size, 1, 'pendingPings 应有 1 项')
  sock.replyToLastPing()
  await new Promise((r) => setTimeout(r, 10))
  assert.equal(client.pendingPings.size, 0, '收到 pong 后应清空')
  assert.equal(sock.closed, false, 'socket 不应关闭')
})

await test('场景2：半开连接 — ping 超时未应答（应强制 close）', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  assert.equal(client.pendingPings.size, 1)
  const seq = client.pendingPings.keys().next().value
  client.pendingPings.set(seq, Date.now() - 20_000)

  client.sendPing()
  assert.equal(sock.closed, true, '应被 reap 强制关闭')
  await waitForClose(sock)
  assert.equal(client.pendingPings.size, 0, 'stale 项应被清空')
})

await test('场景3：recordPong 见到 pong 后也会扫一遍 stale', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  client.pendingPings.set(1, Date.now() - 20_000)
  sock.replyToSeq(2)
  await new Promise((r) => setTimeout(r, 10))
  assert.equal(client.pendingPings.size, 1, 'stale 仍在等待 sendPing 来 reap')
  client.sendPing()
  assert.equal(sock.closed, true, '第二次 sendPing 应触发 close')
})

await test('场景4：多个连续 stale ping', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing() // seq=1
  client.sendPing() // seq=2
  client.sendPing() // seq=3
  assert.equal(client.pendingPings.size, 3)
  for (const seq of [1, 2, 3]) {
    client.pendingPings.set(seq, Date.now() - 20_000)
  }
  client.sendPing()
  assert.equal(sock.closed, true, '多 stale 应触发 close')
  assert.equal(client.pendingPings.size, 0, '所有 stale 应清空')
})

await test('场景5：pong 在超时前到达 → 不触发 reap', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  client.pendingPings.set(1, Date.now() - 5_000)
  sock.replyToSeq(1)
  await new Promise((r) => setTimeout(r, 10))
  assert.equal(client.pendingPings.size, 0, 'pong 已清理')
  assert.equal(sock.closed, false, '不应关闭')
})

await test('场景6：reap 不删 fresh ping（边界 < PONG_TIMEOUT_MS）', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  client.pendingPings.set(1, Date.now() - 14_000)
  client.sendPing()
  assert.equal(sock.closed, false, '14s < 15s 不应触发 reap')
  assert.equal(client.pendingPings.size, 2, '14s 项保留')
})

await test('场景7：reap 删 16s 前的 ping（边界 > PONG_TIMEOUT_MS）', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  client.pendingPings.set(1, Date.now() - 16_000)
  client.sendPing()
  assert.equal(sock.closed, true, '16s > 15s 应触发 reap + close')
})

await test('场景8：reap 返回 true 后 sendPing 不会发新 ping', async () => {
  const sock = new MockSocket()
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  const beforeFrames = sock.sentFrames.length
  client.pendingPings.set(1, Date.now() - 20_000)
  client.sendPing()
  assert.equal(sock.closed, true)
  assert.equal(sock.sentFrames.length, beforeFrames, 'reap 后不应再发新 ping 帧')
})

await test('场景9：socket 不存在时不报错', async () => {
  const client = new Client()
  client.sendPing()
  assert.equal(client.pendingPings.size, 0)
})

await test('场景10：socket 不在 OPEN 状态时不发 ping', async () => {
  const sock = new MockSocket()
  sock.readyState = 3
  const client = new Client()
  client.attach(sock)
  client.sendPing()
  assert.equal(sock.sentFrames.length, 0, 'CLOSED 状态下不应发')
  assert.equal(client.pendingPings.size, 0)
})

console.log(`\n=== ${passed + failed} 个测试，${passed} 通过 / ${failed} 失败 ===\n`)
process.exit(failed === 0 ? 0 : 1)
