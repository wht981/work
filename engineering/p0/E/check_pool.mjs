// Offline probe of four pinned Orca v1.4.291 modules. No desktop, account or child processes.
import assert from 'node:assert/strict'
import { createHash, randomUUID } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { stripTypeScriptTypes } from 'node:module'
import { isAbsolute, join } from 'node:path'
import { runInNewContext } from 'node:vm'

assert(process.permission && process.argv.length === 3, 'See E4.md for the restricted Node command')
const root = join(process.argv[2], 'src/main/codex')
function fragment(path, digest, start, end) {
  const code = readFileSync(join(root, path), 'utf8')
  assert.equal(createHash('sha256').update(code).digest('hex'), digest, path)
  return code.split('\n').slice(start - 1, end).join('\n').replace(/^export /gm, '')
}
const base = 'app-server/shared-servers/codex-shared-server-'
const source = [
  fragment(base+'key.ts', '3b3fe2792496c79d0dde86a3b4dee6915f0346eb68266d42f3fe1f4ff7f2a451', 18, 148),
  fragment(base+'memory-ceiling.ts', 'e6c177e45aa1666b55314400c9d85c11964d421dfc1404ae502c389e4a00a77c', 5, 107),
  fragment(base+'pool.ts', '066a75a56b4328558b109dcd0b8773466acaaf4b075a83f6c207f5538f19f74d', 32, 327),
  fragment('structured/acquisition/codex-structured-connection-opener.ts',
    'd2b5b3f241773a428288bbb15e9b2a4d3b7e86fbdb9fdc170372b90f01582f69', 27, 157),
].join('\n')

// Only the fixed excerpts above run. Replace external dependencies with synthetic inputs.
const servers = [], timers = []
const noop = () => {}
class Host {
  constructor(spec, freed) {
    Object.assign(this, {spec, freed, pid: servers.length + 1, leases: new Set(), stops: 0,
      keep: {endedChats: new Set(), settleQuit: noop}})
    this.ready = new Promise(resolve => { this.releaseStartup = resolve })
    servers.push(this)
  }
  async stop() { this.stops++; return true }
}
class Lease {
  constructor(host) { this.host = host }
  async announce() {}
  leave() {
    assert(this.host.leases.delete(this))
    this.host.freed(this.host)
  }
}
const deps = {
  createHash, randomUUID, isAbsolute, process: {platform: 'darwin'},
  ORCA_AGENT_SESSION_ID_ENV: 'ID', ORCA_AGENT_SESSION_SPAWN_TOKEN_ENV: 'TAG',
  NATIVE_CHAT_SCRATCH_DIR_ENV: 'SCRATCH', LEGACY_NATIVE_CHAT_VISUALS_DIR_ENV: 'VIS',
  parseCodexCliVersion: () => null, homedir: () => '/blank',
  CodexSharedServer: Host, CodexSharedServerLease: Lease,
  CodexKeptServers: class { noteAttached() {} placeRun() {} forget() {} },
  onProviderRelayQuit: noop, providerRelayQuitting: () => false,
  providerRelayPlacedRunOf: () => null, codexPooledRunOf: () => null,
  spawnRelayedCodexAppServerConnection: () => async () => ({own: true}),
  providerRelayFrontPinned: () => false, reportCodexServerLaunch: noop,
  refuseFrontOutsideRelay: noop, takeProviderRelayHandedBack: noop, codexSkillRoots: () => [],
  readExecutableNames: noop, collectSubtree: (_, pid) => [pid],
  setTimeout(fn, ms) {
    const timer = {fn, ms, unref: noop}
    timers.push(timer)
    return timer
  },
  clearTimeout(timer) { timer.cancelled = true },
}
const [Pool, opener, limit] = runInNewContext(
  stripTypeScriptTypes(source, {mode: 'transform'}) +
  '\n;[CodexSharedServerPool, codexConnectionOpener, CODEX_SHARED_SERVER_MEMORY_CEILING_BYTES]',
  deps, {timeout: 3000})
const pool = new Pool(noop)
pool.ceiling.sampleIfStale = noop // Supply a synthetic process table explicitly below.
const launch = {command: 'sample', args: ['app-server'], env: {CODEX_HOME: '/a'}, cwd: '/tree'}
function open(id, patch = {}, options = {}) {
  return pool.open({...launch, ...patch}, {}, {sessionId: id, codexVersion: 'mock', skillRoots: [], ...options})
}
async function launched(promise, expected) {
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(servers.length, expected)
  servers[expected - 1].releaseStartup()
  return promise
}
const [a, b] = await launched(Promise.all([open('A'), open('B', {cwd: '/other'})]), 1)
assert.equal(a.host, b.host)
assert.equal(a.host.leases.size, 2)
await launched(open('C', {env: {CODEX_HOME: '/b'}}), 2)
await launched(open('D', {args: ['-c', 'x=1', 'app-server']}), 3)
await launched(open('E', {}, {skillRoots: ['/extra']}), 4)
console.log('PASS concurrent opens joined one pending start | profile, args, skills split')

for (const [sharedServers, customCommand, platform] of [
  [false, false, 'darwin'], [true, true, 'darwin'], [true, false, 'win32']
]) {
  const choose = opener({sharedServers: () => sharedServers}, 'F', {customCommand}, {}, platform, () => pool)
  assert.equal((await choose(launch)).own, true)
}
const shared = opener({sharedServers: () => true}, 'P', {codexVersion: 'mock'}, {}, 'darwin', () => pool)
const joined = await shared(launch)
assert.equal(joined.host, a.host)
joined.leave()
assert.equal(servers.length, 4)
console.log('PASS fresh open bypassed shared pool | disabled, custom command, Windows')

const sample = memory => pool.ceiling.sample({
  byPid: new Map([[1, {name: 'codex', memory}], [9, {name: 'tool', memory: limit}]]),
  childrenOf: new Map([[1, [9]]])
})
assert.equal(limit, 1.5 * 1024 ** 3)
await sample(limit)
assert(!a.host.draining)
await sample(limit + 1)
assert(a.host.draining)
const next = await launched(open('G'), 5)
assert.notEqual(next.host, a.host)
a.leave()
assert.equal(a.host.stops, 0)
b.leave()
assert.equal(a.host.stops, 1)
console.log('PASS at ceiling still eligible | +1 byte drains | old host stops after last lease')

next.leave()
const old = timers.at(-1)
assert.equal(old.ms, 60000)
const back = await open('H')
assert(old.cancelled)
assert.equal(back.host, next.host)
assert.equal(back.host.stops, 0)
back.leave()
const last = timers.at(-1)
assert.notEqual(last, old)
last.fn()
assert.equal(back.host.stops, 1)
console.log('PASS idle reuse cancelled first timer | next idle expiry stopped fixture')
