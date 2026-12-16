import { describe, it, expect } from 'vitest'
import router from '@/router'

describe('dashboard router', () => {
  it('keeps legacy URL redirects working', () => {
    const routes = router.getRoutes()
    expect(routes.find((r) => r.path === '/tokens')?.redirect).toBe('/settings/tokens')
    expect(routes.find((r) => r.path === '/settings/authentication')?.redirect).toBe('/settings/sso')
  })

  it('registers the notify pages behind the notify capability gate', () => {
    const routes = router.getRoutes()
    for (const name of ['NotifyWebhooks', 'NotifyRules', 'NotifyDelivery']) {
      const route = routes.find((r) => r.name === name)
      expect(route, `missing route ${name}`).toBeTruthy()
      expect(route?.meta.requiresNotify).toBe(true)
    }
  })

  it('routes unknown paths to the error page', () => {
    const routes = router.getRoutes()
    expect(routes.find((r) => r.path === '/:pathMatch(.*)*')?.redirect).toBe('/error/404')
  })
})
