import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { nextTick } from 'vue'
import { createRouter, createMemoryHistory } from 'vue-router'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const apiGet = vi.fn()
const apiPut = vi.fn()
const apiPost = vi.fn()
const apiDelete = vi.fn()

vi.mock('@/api/client', () => ({
  default: {
    get: (...args: unknown[]) => apiGet(...args),
    put: (...args: unknown[]) => apiPut(...args),
    post: (...args: unknown[]) => apiPost(...args),
    delete: (...args: unknown[]) => apiDelete(...args),
  },
}))

vi.mock('@/stores/auth', () => ({
  useAuthStore: () => ({
    canOperate: true,
    canManage: true,
    isAdmin: true,
    user: { role: 'Admin' },
    fetchProfile: vi.fn(),
  }),
}))

vi.mock('@/stores/capabilities', () => ({
  useCapabilitiesStore: () => ({
    auth: true,
    isolation: false,
    customLogo: false,
    refresh: vi.fn(),
    ensureDiscovered: vi.fn(),
  }),
}))

import ApiTokens from '@/views/ApiTokens.vue'

const router = () =>
  createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/', component: { template: '<div />' } },
      { path: '/login', component: { template: '<div />' } },
    ],
  })

const tokenRow = {
  id: 't1',
  name: 'ci',
  token_prefix: 'su_abc…',
  role: 'viewer',
  created_at: 1,
  last_used_at: null,
  expires_at: null,
  purpose: 'automation',
}

function mockTokens() {
  apiGet.mockImplementation((url: string) => {
    if (url === '/api/v1/auth/tokens') return Promise.resolve({ data: [tokenRow] })
    if (url === '/api/v1/auth/status')
      return Promise.resolve({
        data: {
          auth_secret_disabled: true,
          can_disable_auth_secret: false,
          auth_secret_login_allowed: false,
          has_admin_token: true,
        },
      })
    return Promise.resolve({ data: {} })
  })
}

function buttonByText(text: RegExp): HTMLButtonElement {
  const btn = Array.from(document.body.querySelectorAll('button')).find((b) =>
    text.test((b.textContent ?? '').trim()),
  ) as HTMLButtonElement | undefined
  expect(btn, `button ${text} must exist`).toBeTruthy()
  return btn!
}

describe('dialog submit errors are shown inside the dialog', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('ApiTokens renew failure is visible inside the renew dialog', async () => {
    mockTokens()
    apiPost.mockRejectedValue({ response: { data: { message: 'token rotation refused' } } })

    const wrapper = mount(ApiTokens, {
      global: { plugins: [router()] },
      attachTo: document.body,
    })
    await flushPromises()

    buttonByText(/^Renew$/).click()
    await nextTick()
    await flushPromises()
    buttonByText(/^Renew token$/).click()
    await nextTick()
    await flushPromises()

    const dialog = Array.from(document.body.querySelectorAll('[role="dialog"]')).find((d) =>
      /Renew token/.test(d.textContent ?? ''),
    )
    expect(dialog?.textContent).toContain('token rotation refused')
    wrapper.unmount()
  })

  it('ApiTokens role change failure is visible inside the role dialog', async () => {
    mockTokens()
    apiPut.mockRejectedValue({ response: { data: { message: 'role change denied' } } })

    const wrapper = mount(ApiTokens, {
      global: { plugins: [router()] },
      attachTo: document.body,
    })
    await flushPromises()

    buttonByText(/^Role$/).click()
    await nextTick()
    await flushPromises()

    // Pick a different role so the confirm button enables.
    const select = document.body.querySelector(
      '[role="dialog"] select',
    ) as HTMLSelectElement | null
    expect(select).toBeTruthy()
    select!.value = 'operator'
    select!.dispatchEvent(new Event('change', { bubbles: true }))
    await nextTick()

    buttonByText(/^Change role$/).click()
    await flushPromises()

    const dialog = Array.from(document.body.querySelectorAll('[role="dialog"]')).find((d) =>
      /Change role for/.test(d.textContent ?? ''),
    )
    expect(dialog?.textContent).toContain('role change denied')
    wrapper.unmount()
  })
})

describe('program forms do not bind two fields to form.group', () => {
  for (const file of ['ProgramCreate.vue', 'ProgramEdit.vue']) {
    it(`${file} only binds form.group once (logical group)`, () => {
      const src = readFileSync(
        resolve(__dirname, '../src/views', file),
        'utf8',
      )
      const matches = src.match(/v-model="form\.group"/g) ?? []
      expect(matches).toHaveLength(1)
      // The stray "Run As Group" input claimed a run-as-group field the
      // backend does not have and silently overwrote the logical group.
      expect(src).not.toContain('Run As Group')
    })
  }
})
