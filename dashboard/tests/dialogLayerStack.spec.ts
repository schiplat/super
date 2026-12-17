import { describe, it, expect, vi, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import { nextTick } from 'vue'
import { createRouter, createMemoryHistory } from 'vue-router'

vi.mock('@/api/client', () => ({
  default: {
    get: vi.fn(() =>
      Promise.resolve({
        data: {
          channels: [],
          inhibition_rules: [],
          delivery_keep_days: 14,
          delivery_db: 'data/notify_delivery.db',
        },
      }),
    ),
    put: vi.fn(() => Promise.resolve({ data: '' })),
    post: vi.fn(() => Promise.resolve({ data: {} })),
  },
}))

vi.mock('@/stores/auth', () => ({
  useAuthStore: () => ({ canOperate: true, canManage: true, isAdmin: true }),
}))

import App from '@/App.vue'
import NotifyLayout from '@/views/notify/NotifyLayout.vue'
import NotifyWebhooks from '@/views/notify/NotifyWebhooks.vue'

async function mountNotify() {
  const router = createRouter({
    history: createMemoryHistory(),
    routes: [
      {
        path: '/settings/notify',
        component: NotifyLayout,
        children: [
          { path: 'webhooks', component: NotifyWebhooks },
          { path: 'rules', component: { template: '<div />' } },
          { path: 'delivery', component: { template: '<div />' } },
        ],
      },
    ],
  })
  await router.push('/settings/notify/webhooks')
  await router.isReady()
  const wrapper = mount(App, { global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return wrapper
}

function zIndexOf(el: Element): number {
  return Number.parseInt((el as HTMLElement).style.zIndex || '0', 10)
}

describe('nested dialogs stack above their parent modal', () => {
  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('paints the validation alert above the still-open New Webhook dialog', async () => {
    const wrapper = await mountNotify()

    const create = Array.from(document.body.querySelectorAll('button')).find((b) =>
      /New Webhook/.test(b.textContent ?? ''),
    ) as HTMLButtonElement
    expect(create).toBeTruthy()
    create.click()
    await nextTick()
    await flushPromises()

    const save = Array.from(document.body.querySelectorAll('button')).find((b) =>
      /Save Webhook/.test(b.textContent ?? ''),
    ) as HTMLButtonElement
    expect(save).toBeTruthy()
    save.click()
    await nextTick()
    await flushPromises()
    await nextTick()
    await flushPromises()

    const dialogs = Array.from(document.body.querySelectorAll<HTMLElement>('[role="dialog"]'))
    expect(dialogs).toHaveLength(2)

    const alert = dialogs.find((d) => /Name is required/.test(d.textContent ?? ''))
    const form = dialogs.find((d) => /New Webhook/.test(d.textContent ?? ''))
    expect(alert, 'validation alert must render').toBeTruthy()
    expect(form, 'parent form modal stays mounted').toBeTruthy()

    // The alert must paint above the parent modal and its own overlay must
    // stay below the alert panel (otherwise the alert looks invisible).
    expect(zIndexOf(alert!)).toBeGreaterThan(zIndexOf(form!))
    const overlays = Array.from(
      document.body.querySelectorAll<HTMLElement>(':scope > [data-state="open"]:not([role="dialog"])'),
    )
    for (const overlay of overlays) {
      expect(zIndexOf(overlay)).toBeLessThan(zIndexOf(alert!))
    }

    wrapper.unmount()
  })

  it('gives later dialogs a higher layer and releases it when they close', async () => {
    const wrapper = await mountNotify()

    const openCreate = () =>
      (
        Array.from(document.body.querySelectorAll('button')).find((b) =>
          /New Webhook/.test(b.textContent ?? ''),
        ) as HTMLButtonElement
      ).click()

    openCreate()
    await nextTick()
    await flushPromises()
    const firstZ = zIndexOf(document.body.querySelector('[role="dialog"]')!)

    // Close and reopen: the reopened dialog should reuse the base layer, not
    // keep climbing forever.
    const cancel = Array.from(document.body.querySelectorAll('button')).find((b) =>
      /^Cancel$/.test((b.textContent ?? '').trim()),
    ) as HTMLButtonElement
    cancel.click()
    await nextTick()
    await flushPromises()
    openCreate()
    await nextTick()
    await flushPromises()

    const reopened = document.body.querySelector<HTMLElement>('[role="dialog"]')!
    expect(zIndexOf(reopened)).toBe(firstZ)

    wrapper.unmount()
  })
})
