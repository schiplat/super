import { createRouter, createWebHistory } from 'vue-router'
import MainLayout from '@/layout/MainLayout.vue'
import ProcessList from '@/views/ProcessList.vue'
import Login from '@/views/Login.vue'
import { useCapabilitiesStore } from '@/stores/capabilities'

// Lazy-loaded routes (Notify UI lives in the shell; it only renders when the
// `notify` plugin is loaded, see the `requiresNotify` guard below).
const License = () => import('@/views/License.vue')
const StackEditor = () => import('@/views/StackEditor.vue')
const ProgramCreate = () => import('@/views/ProgramCreate.vue')
const ProgramEdit = () => import('@/views/ProgramEdit.vue');

const ErrorPage = () => import('@/views/ErrorPage.vue')

const router = createRouter({
  history: createWebHistory(),
  routes: [
    {
      path: '/login',
      name: 'Login',
      component: Login,
      meta: { requiresAuth: true },
    },
    {
      // Terminal-initiated SSO sign-in: any signed-in role can approve, and
      // the CLI session inherits that role.
      path: '/auth/cli',
      name: 'CliApprove',
      component: () => import('@/views/CliApprove.vue'),
      meta: { requiresAuth: true },
    },
    {
      path: '/error/:code',
      name: 'Error',
      component: ErrorPage,
      meta: { title: 'Error' }
    },
    {
      path: '/',
      name: 'shell',
      component: MainLayout,
      children: [
        {
          path: '',
          name: 'Overview',
          component: () => import('@/views/Overview.vue'),
        },
        {
          path: 'programs',
          name: 'Programs',
          component: ProcessList
        },
        {
          path: 'events',
          name: 'Events',
          component: () => import('@/views/Events.vue'),
        },
        {
          path: 'programs/:id',
          name: 'ProgramDetail',
          component: () => import('@/views/ProgramDetail.vue'),
        },
        {
          path: 'license',
          name: 'License',
          component: License
        },
        {
          path: 'settings/general',
          name: 'GeneralSettings',
          component: () => import('@/views/GeneralSettings.vue'),
        },
        {
          path: 'settings/sso',
          name: 'AuthSettings',
          component: () => import('@/views/AuthSettings.vue'),
        },
        {
          path: 'settings/notify',
          name: 'Notify',
          component: () => import('@/views/notify/NotifyLayout.vue'),
          meta: { requiresNotify: true },
          children: [
            { path: '', redirect: '/settings/notify/webhooks' },
            {
              path: 'webhooks',
              name: 'NotifyWebhooks',
              component: () => import('@/views/notify/NotifyWebhooks.vue'),
              meta: { requiresNotify: true },
            },
            {
              path: 'rules',
              name: 'NotifyRules',
              component: () => import('@/views/notify/NotifyRules.vue'),
              meta: { requiresNotify: true },
            },
            {
              path: 'delivery',
              name: 'NotifyDelivery',
              component: () => import('@/views/notify/NotifyDelivery.vue'),
              meta: { requiresNotify: true },
            },
          ],
        },
        // Old URLs: bookmarks and docs linked here before the renames.
        {
          path: 'settings/authentication',
          redirect: '/settings/sso',
        },
        {
          path: 'tokens',
          redirect: '/settings/tokens',
        },
        {
          path: 'settings/tokens',
          name: 'ApiTokens',
          component: () => import('@/views/ApiTokens.vue'),
        },
        {
          path: 'settings/audit',
          name: 'Audit',
          component: () => import('@/views/Audit.vue'),
        },
        {
          path: 'settings/branding',
          name: 'Branding',
          component: () => import('@/views/Branding.vue'),
        },
        {
          path: 'stacks',
          alias: '/stack',
          name: 'StackEditor',
          component: StackEditor
        },
        {
          path: 'programs/new',
          name: 'ProgramCreate',
          component: ProgramCreate
        },
        {
          path: 'programs/:id/edit',
          name: 'ProgramEdit',
          component: ProgramEdit
        },
      ]
    },

    // Catch-all for undefined routes
    {
      path: '/:pathMatch(.*)*',
      redirect: '/error/404'
    }
  ]
})

router.beforeEach(async (to) => {
  const caps = useCapabilitiesStore()
  await caps.ensureDiscovered()

  if (to.meta.requiresNotify && !caps.notify) {
    return { path: '/' }
  }
  if (to.meta.requiresAuth && !caps.auth) {
    return { path: '/' }
  }

  // Auth gate active: require a session for app pages (not login/error).
  if (
    caps.auth &&
    !localStorage.getItem('super_token') &&
    to.path !== '/login' &&
    !to.path.startsWith('/error')
  ) {
    return { path: '/login', query: { redirect: to.fullPath } }
  }

  return true
})

export default router
