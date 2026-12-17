import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { defineComponent, nextTick } from 'vue'
import { createRouter, createMemoryHistory } from 'vue-router'

const apiPut = vi.fn(() => Promise.resolve({ data: '' }))
const apiGet = vi.fn(() =>
  Promise.resolve({
    data: {
      channels: [],
      inhibition_rules: [],
      delivery_keep_days: 14,
      delivery_db: 'data/notify_delivery.db',
    },
  }),
)

vi.mock('@/api/client', () => ({
  default: {
    get: (...args: unknown[]) => apiGet(...args),
    put: (...args: unknown[]) => apiPut(...args),
    post: vi.fn(() => Promise.resolve({ data: {} })),
  },
}))

vi.mock('@/stores/auth', () => ({
  useAuthStore: () => ({ canOperate: true, canManage: true, isAdmin: true }),
}))

// Auto-accept alert/confirm dialogs so saveForm can complete.
vi.mock('@/lib/app-dialog', () => ({
  alertDialog: vi.fn(async () => {}),
  confirmDialog: vi.fn(async () => true),
}))

import NotifyLayout from '@/views/notify/NotifyLayout.vue'
import NotifyWebhooks from '@/views/notify/NotifyWebhooks.vue'

async function mountWebhooks() {
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      {
        path: '/settings/notify',
        component: NotifyLayout,
        children: [
          { path: '', redirect: '/settings/notify/webhooks' },
          { path: 'webhooks', component: NotifyWebhooks },
          { path: 'rules', component: defineComponent({ template: '<div />' }) },
          { path: 'delivery', component: defineComponent({ template: '<div />' }) },
        ],
      },
    ],
  })
  await router.push('/settings/notify/webhooks')
  await router.isReady()
  const Root = defineComponent({ template: '<router-view />' })
  const wrapper = mount(Root, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return wrapper
}

function setInput(selector: string, value: string) {
  const el = document.body.querySelector(selector) as HTMLInputElement
  expect(el).toBeTruthy()
  el.value = value
  el.dispatchEvent(new Event('input', { bubbles: true }))
}

describe('New Webhook creation', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    apiGet.mockClear()
    apiPut.mockClear()
  })

  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('persists a brand-new channel via full-config PUT, not PUT /channel', async () => {
    await mountWebhooks()

    // Open the New Webhook dialog.
    const create = Array.from(document.body.querySelectorAll('button')).find((b) =>
      /New Webhook/.test(b.textContent ?? ''),
    ) as HTMLButtonElement
    expect(create).toBeTruthy()
    create.click()
    await nextTick()

    setInput('#wh-name', 'Production Alerts')
    setInput('#wh-url', 'https://example.com/hook')
    await nextTick()

    // Save.
    const save = Array.from(document.body.querySelectorAll('button')).find((b) =>
      /Save Webhook/.test(b.textContent ?? ''),
    ) as HTMLButtonElement
    expect(save).toBeTruthy()
    save.click()
    await flushPromises()

    // The create path must use the full-config endpoint (the only one that
    // can add a new id); PUT /notify/channel only updates existing ids and
    // returned 400 "channel not found".
    const putCalls = apiPut.mock.calls
    expect(putCalls.length).toBeGreaterThan(0)
    const configPut = putCalls.find((c) => c[0] === '/api/v1/system/notify')
    expect(configPut).toBeTruthy()
    expect(putCalls.some((c) => c[0] === '/api/v1/system/notify/channel')).toBe(false)

    const body = configPut![1] as {
      channels: { name: string; config: { url: string } }[]
      inhibition_rules: unknown[]
      delivery_keep_days: number
      delivery_db: string
    }
    expect(body.channels).toHaveLength(1)
    expect(body.channels[0].name).toBe('Production Alerts')
    expect(body.channels[0].config.url).toBe('https://example.com/hook')
    // Rules and delivery settings must be preserved, not dropped.
    expect(body.inhibition_rules).toEqual([])
    expect(body.delivery_keep_days).toBe(14)
    expect(body.delivery_db).toBe('data/notify_delivery.db')
  })
})
