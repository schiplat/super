import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { defineComponent } from 'vue'
import { createRouter, createMemoryHistory } from 'vue-router'

vi.mock('@/api/client', () => ({
  default: {
    get: vi.fn(() =>
      Promise.resolve({
        data: { channels: [], inhibition_rules: [], delivery_keep_days: 14, delivery_db: 'data/notify_delivery.db' },
      }),
    ),
    put: vi.fn(() => Promise.resolve({ data: '' })),
    post: vi.fn(() => Promise.resolve({ data: {} })),
  },
}))

vi.mock('@/stores/auth', () => ({
  useAuthStore: () => ({ canOperate: true, canManage: true, isAdmin: true }),
}))

import NotifyLayout from '@/views/notify/NotifyLayout.vue'
import NotifyWebhooks from '@/views/notify/NotifyWebhooks.vue'
import NotifyRules from '@/views/notify/NotifyRules.vue'
import NotifyDelivery from '@/views/notify/NotifyDelivery.vue'

function makeRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      {
        path: '/settings/notify',
        component: NotifyLayout,
        children: [
          { path: '', redirect: '/settings/notify/webhooks' },
          { path: 'webhooks', component: NotifyWebhooks },
          { path: 'rules', component: NotifyRules },
          { path: 'delivery', component: NotifyDelivery },
        ],
      },
    ],
  })
}

async function mountAt(path: string) {
  const router = makeRouter()
  await router.push(path)
  await router.isReady()
  const Root = defineComponent({ template: '<router-view />' })
  const wrapper = mount(Root, { global: { plugins: [router] } })
  await flushPromises()
  return { wrapper, router }
}

function headerButton(wrapper: ReturnType<typeof mount>) {
  return wrapper.findAll('button').find((b) => /New (Webhook|Rule)/.test(b.text()))
}

describe('notify header action', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('keeps the Create button after switching tabs and returning', async () => {
    const { wrapper, router } = await mountAt('/settings/notify/webhooks')
    expect(headerButton(wrapper)?.text()).toContain('New Webhook')

    await router.push('/settings/notify/rules')
    await flushPromises()
    expect(headerButton(wrapper)?.text()).toContain('New Rule')

    await router.push('/settings/notify/delivery')
    await flushPromises()
    expect(headerButton(wrapper)).toBeUndefined()

    await router.push('/settings/notify/webhooks')
    await flushPromises()
    expect(headerButton(wrapper)?.text()).toContain('New Webhook')

    await router.push('/settings/notify/rules')
    await flushPromises()
    expect(headerButton(wrapper)?.text()).toContain('New Rule')
  })

  it('keeps the Advanced template section collapsed by default', async () => {
    const { wrapper } = await mountAt('/settings/notify/webhooks')
    const create = headerButton(wrapper)
    expect(create).toBeTruthy()
    await create!.trigger('click')
    await flushPromises()
    expect(document.body.querySelector('#wh-advanced-panel')).toBeNull()
    const toggle = document.body.querySelector(
      'button[aria-controls="wh-advanced-panel"]',
    ) as HTMLButtonElement | null
    expect(toggle).toBeTruthy()
    expect(toggle!.getAttribute('aria-expanded')).toBe('false')
    toggle!.click()
    await flushPromises()
    expect(document.body.querySelector('#wh-advanced-panel')).not.toBeNull()
  })

  it('offers a generic default template and a docs link for variables', async () => {
    const { wrapper } = await mountAt('/settings/notify/webhooks')
    headerButton(wrapper)!.trigger('click')
    await flushPromises()
    const toggle = document.body.querySelector(
      'button[aria-controls="wh-advanced-panel"]',
    ) as HTMLButtonElement
    toggle.click()
    await flushPromises()

    const docsLink = document.body.querySelector(
      '#wh-advanced-panel a[href*="event-notifications/#template-variables"]',
    ) as HTMLAnchorElement | null
    expect(docsLink).toBeTruthy()

    const textarea = document.body.querySelector('#wh-template') as HTMLTextAreaElement
    expect(textarea.placeholder).toContain('"event": "{{ type }}"')
    expect(textarea.value).toBe('')

    const insert = Array.from(document.body.querySelectorAll('button')).find((b) =>
      /Insert default template/.test(b.textContent ?? ''),
    ) as HTMLButtonElement
    expect(insert).toBeTruthy()
    insert.click()
    await flushPromises()
    expect(textarea.value).toContain('"event": "{{ type }}"')
    expect(textarea.value).toContain('{{ json_quote payload }}')
  })
})
