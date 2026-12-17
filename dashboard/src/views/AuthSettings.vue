<script setup lang="ts">
/**
 * Authentication settings, composed after buz's SSO page: a status strip,
 * then a two-column grid — the provider connection (and the registration
 * URIs) in the main column, the access policy in the 320px sidebar. The role
 * rules, sessions, and audit log follow full-width below.
 *
 * The client secret is write-only — the API never echoes it back; typing one
 * replaces the stored value on the next "Save & apply".
 */
import { computed, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import {
  ArrowDown,
  ArrowUp,
  BookOpen,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  ExternalLink,
  Plus,
  Sparkles,
  Trash2,
} from 'lucide-vue-next'
import apiClient from '@/api/client'
import BasePagination from '@/components/BasePagination.vue'
import UiButton from '@/components/ui/UiButton.vue'
import UiDataTable from '@/components/ui/UiDataTable.vue'
import type { DataColumn } from '@/types/ui'
import UiDialog from '@/components/ui/UiDialog.vue'
import UiField from '@/components/ui/UiField.vue'
import UiInput from '@/components/ui/UiInput.vue'
import UiNotice from '@/components/ui/UiNotice.vue'
import UiSection from '@/components/ui/UiSection.vue'
import UiStatusChip from '@/components/ui/UiStatusChip.vue'
import UiSwitch from '@/components/ui/UiSwitch.vue'
import type {
  RoleRule,
  SsoAuditEvent,
  SsoConfig,
  SsoConfigView,
  SsoDeniedIdentity,
  SsoGate,
  SsoProbe,
  SsoRole,
  SsoSession,
} from '@/types/sso'

const router = useRouter()

interface RuleDraft {
  sub: string
  email: string
  groups: string
  role: SsoRole
}

const view = ref<SsoConfigView | null>(null)
const config = ref<SsoConfig>(emptyConfig())
const rules = ref<RuleDraft[]>([])
const secret = ref('')
const replacingSecret = ref(false)
const sessionHours = ref('12')
const idleMinutes = ref('60')

const loading = ref(true)
const saving = ref(false)
const testing = ref(false)
const disabling = ref(false)
const showDisable = ref(false)
/** Shown inside the Disable SSO dialog: a page-level notice sits behind the modal. */
const disableError = ref('')

const errors = ref<string[]>([])
const notice = ref<{ tone: 'info' | 'success' | 'warning' | 'danger'; text: string } | null>(null)
const probe = ref<SsoProbe | null>(null)

const sessions = ref<SsoSession[]>([])
const audit = ref<SsoAuditEvent[]>([])
const auditPage = ref(1)
const auditPageSize = ref(20)
const auditTotal = ref(0)
const auditLoading = ref(false)
/** Identities the role rules rejected — derived from auth_events, read-only. */
const denied = ref<SsoDeniedIdentity[]>([])
const deniedDays = ref(7)
const copiedKey = ref('')

/** Signet — our open-source identity platform, the recommended IdP for superd. */
const SIGNET_URL = 'https://github.com/schiplat/signet'
const SIGNET_RELEASES_URL = 'https://github.com/schiplat/signet/releases'
const SIGNET_DOCKER_URL = 'https://hub.docker.com/r/schiplat/signet'
const SIGNET_CLIENT_DOC_URL =
  'https://github.com/schiplat/signet/blob/master/docs/client-integration.md'
const SUPER_SSO_DOC_URL = 'https://super.docs.sconts.com/docs/02-essentials/sso/'

const signetSnippet = `# 1. Shared network + PostgreSQL for Signet
docker network create signet-net
docker run -d --restart unless-stopped --name signet-db --network signet-net \\
  -e POSTGRES_USER=signet -e POSTGRES_PASSWORD=signet -e POSTGRES_DB=signet \\
  postgres:16-alpine

# 2. Signet (Docker Hub: schiplat/signet) — dashboard embedded
docker run -d --restart unless-stopped --name signet --network signet-net -p 8443:8443 \\
  -e SIGNET_DATABASE_URL=postgres://signet:signet@signet-db:5432/signet \\
  -v signet_data:/app/data \\
  schiplat/signet:latest`

/** The guide collapses once SSO is configured; the manual toggle is remembered. */
const GUIDE_KEY = 'super_signet_guide_hidden'
function readGuideHidden(): boolean | null {
  try {
    const value = localStorage.getItem(GUIDE_KEY)
    if (value === '1') return true
    if (value === '0') return false
    return null
  } catch {
    return null
  }
}
const guideOpen = ref(readGuideHidden() !== true)
function toggleGuide() {
  guideOpen.value = !guideOpen.value
  try {
    localStorage.setItem(GUIDE_KEY, guideOpen.value ? '0' : '1')
  } catch {
    // storage unavailable — the toggle still works for this page view
  }
}

/** Fill the fields that follow Signet's canonical OIDC client setup. */
function applySignetPreset() {
  // `groups` is what makes group-based role rules work on Signet; the
  // registered Signet client must allow the same scope list.
  config.value.scopes = 'openid profile email groups'
  config.value.groups_claim = 'groups'
  config.value.token_auth_method = 'client_secret_basic'
  notice.value = {
    tone: 'info',
    text: 'Signet preset applied — scopes now include groups (register the same scopes on the Signet client). Add your Signet issuer URL, client ID, and client secret, then Save & apply.',
  }
}

// Client-side pagination for the local sessions and denied sign-in tables.
const sessionPage = ref(1)
const sessionPageSize = ref(10)
const pagedSessions = computed(() => {
  const start = (sessionPage.value - 1) * sessionPageSize.value
  return sessions.value.slice(start, start + sessionPageSize.value)
})
const deniedPage = ref(1)
const deniedPageSize = ref(10)
const pagedDenied = computed(() => {
  const start = (deniedPage.value - 1) * deniedPageSize.value
  return denied.value.slice(start, start + deniedPageSize.value)
})

watch([() => sessions.value.length, sessionPageSize], () => {
  const max = Math.max(1, Math.ceil(sessions.value.length / sessionPageSize.value))
  if (sessionPage.value > max) sessionPage.value = max
})
watch([() => denied.value.length, deniedPageSize], () => {
  const max = Math.max(1, Math.ceil(denied.value.length / deniedPageSize.value))
  if (deniedPage.value > max) deniedPage.value = max
})

/** Live gate facts from /auth/status (secret source) — best-effort probe. */
const authStatus = ref<{ token_management: boolean; secret_source: string | null } | null>(null)

const breakGlassLabel = computed(() => {
  switch (authStatus.value?.secret_source) {
    case 'config':
      return 'set in conf/super.toml'
    case 'generated':
      return 'auto-generated · data/auth_secret.generated'
    case 'placeholder':
      return 'loopback placeholder only'
    default:
      return 'not configured'
  }
})

const gate = computed<SsoGate>(() => view.value?.gate ?? 'none')
const gateLabel: Record<SsoGate, string> = {
  none: 'No authentication',
  secret: 'Static auth_secret',
  sso: 'SSO (OIDC)',
}
const gateTone = computed(
  () =>
    ({
      none: 'warning',
      secret: 'info',
      sso: 'success',
    })[gate.value] as 'warning' | 'info' | 'success',
)
const secretStored = computed(() => !!view.value?.secret_updated_at)
const ssoConfigured = computed(() => !!view.value?.configured)

const redirectUri = computed(
  () =>
    view.value?.redirect_uri ??
    `${config.value.public_base_url.replace(/\/$/, '')}/api/v1/auth/oidc/callback`,
)
const backchannelUri = computed(
  () =>
    view.value?.backchannel_logout_uri ??
    `${config.value.public_base_url.replace(/\/$/, '')}/api/v1/auth/oidc/backchannel-logout`,
)
const postLogoutUri = computed(
  () =>
    view.value?.post_logout_redirect_uri ??
    `${config.value.public_base_url.replace(/\/$/, '')}/login?signedout=1`,
)

/** The three URIs an IdP app registration needs. */
const registrationUris = computed(() => [
  { key: 'callback', label: 'Callback', what: 'sign-in', value: redirectUri.value },
  {
    key: 'backchannel',
    label: 'Back-channel logout',
    what: 'instant revocation',
    value: backchannelUri.value,
  },
  {
    key: 'landing',
    label: 'Post-logout landing',
    what: 'unified sign-out',
    value: postLogoutUri.value,
  },
])

/** null = unknown: neither a probe nor cached discovery answered yet. */
const endSessionAvailable = computed<boolean | null>(() => {
  if (probe.value?.ok) return probe.value.end_session_available === true
  if (view.value?.end_session_available !== null && view.value?.end_session_available !== undefined)
    return view.value.end_session_available
  return null
})

const sessionColumns: DataColumn[] = [
  { key: 'user', label: 'User' },
  { key: 'role', label: 'Role' },
  { key: 'seen', label: 'Last seen' },
  { key: 'expires', label: 'Expires' },
  { key: 'actions', label: '', align: 'right' },
]

const auditColumns: DataColumn[] = [
  { key: 'time', label: 'Time' },
  { key: 'kind', label: 'Event' },
  { key: 'user', label: 'User' },
  { key: 'ip', label: 'IP' },
  { key: 'detail', label: 'Detail' },
]

function emptyConfig(): SsoConfig {
  return {
    enabled: false,
    issuer: '',
    client_id: '',
    public_base_url: typeof window === 'undefined' ? '' : window.location.origin,
    scopes: 'openid profile email',
    groups_claim: 'groups',
    token_auth_method: 'client_secret_basic',
    role_rules: [],
    session_ttl_secs: 12 * 60 * 60,
    idle_timeout_secs: 60 * 60,
    allow_insecure_issuer: false,
  }
}

function apiError(error: any): string {
  const data = error?.response?.data
  if (Array.isArray(data?.errors) && data.errors.length) return data.errors.join('; ')
  return data?.message || data?.error || error?.message || 'Request failed'
}

function formatTime(seconds: number | null | undefined): string {
  if (!seconds) return '—'
  return new Date(seconds * 1000).toLocaleString()
}

function shortSub(sub: string): string {
  return sub.length > 14 ? `${sub.slice(0, 14)}…` : sub
}

function rulesFromConfig(config: SsoConfig): RuleDraft[] {
  return config.role_rules.map((rule) => ({
    sub: rule.match.sub ?? '',
    email: rule.match.email ?? '',
    groups: (rule.match.groups_any ?? []).join(', '),
    role: rule.role,
  }))
}

function rulesPayload(): RoleRule[] {
  return rules.value.map((rule) => {
    const match: RoleRule['match'] = {}
    if (rule.sub.trim()) match.sub = rule.sub.trim()
    if (rule.email.trim()) match.email = rule.email.trim()
    const groups = rule.groups
      .split(',')
      .map((group) => group.trim())
      .filter(Boolean)
    if (groups.length) match.groups_any = groups
    return { match, role: rule.role }
  })
}

async function load() {
  loading.value = true
  notice.value = null
  try {
    const [configResponse, sessionsResponse, auditResponse] = await Promise.all([
      apiClient.get<SsoConfigView>('/api/v1/auth/oidc/config'),
      apiClient.get<{ sessions: SsoSession[] }>('/api/v1/auth/oidc/sessions'),
      apiClient.get<{ events: SsoAuditEvent[]; total: number }>('/api/v1/auth/oidc/audit', {
        params: { page: auditPage.value, page_size: auditPageSize.value },
      }),
    ])
    view.value = configResponse.data
    config.value = configResponse.data.config ?? emptyConfig()
    rules.value = rulesFromConfig(config.value)
    // Without an explicit manual choice, a configured instance starts with the
    // guide collapsed; an unconfigured one opens with it so the first step is
    // right there. A manual Hide/Show survives reloads via localStorage.
    if (readGuideHidden() === null) guideOpen.value = !configResponse.data.configured
    sessionHours.value = String(Math.round(config.value.session_ttl_secs / 3600))
    idleMinutes.value = String(Math.round(config.value.idle_timeout_secs / 60))
    sessions.value = sessionsResponse.data.sessions ?? []
    audit.value = auditResponse.data.events ?? []
    auditTotal.value = auditResponse.data.total ?? 0
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    loading.value = false
  }
  await loadDenied()

  // Gate facts are a separate, best-effort probe: `/auth/status` answers 404
  // when no gate exists (loopback dev), which must not fail the page.
  try {
    const statusResponse = await apiClient.get('/api/v1/auth/status')
    authStatus.value = {
      token_management: statusResponse.data?.token_management === true,
      secret_source: statusResponse.data?.secret_source ?? null,
    }
  } catch {
    authStatus.value = { token_management: false, secret_source: null }
  }
}

async function save() {
  errors.value = []
  notice.value = null
  probe.value = null

  const hours = Number(sessionHours.value)
  const minutes = Number(idleMinutes.value)
  if (!Number.isFinite(hours) || hours <= 0 || !Number.isFinite(minutes) || minutes <= 0) {
    errors.value = ['Session lifetime and idle timeout must be positive numbers.']
    return
  }
  const roleRules = rulesPayload()
  if (roleRules.some((rule) => Object.keys(rule.match).length === 0)) {
    errors.value = ['Every role rule needs at least one selector (sub, email, or group).']
    return
  }
  if (config.value.enabled && roleRules.length === 0) {
    errors.value = ['Enabling SSO needs at least one role rule; otherwise nobody can sign in.']
    return
  }

  saving.value = true
  try {
    // A typed secret always replaces the stored one (write-only field).
    if (secret.value) {
      await apiClient.post('/api/v1/auth/oidc/secret', { secret: secret.value })
      secret.value = ''
      replacingSecret.value = false
    }
    const payload: SsoConfig = {
      ...config.value,
      role_rules: roleRules,
      session_ttl_secs: Math.round(hours * 3600),
      idle_timeout_secs: Math.round(minutes * 60),
    }
    const response = await apiClient.put<SsoConfigView>('/api/v1/auth/oidc/config', payload)
    view.value = response.data
    config.value = response.data.config ?? payload
    rules.value = rulesFromConfig(config.value)
    if (response.data.configured && readGuideHidden() !== false) guideOpen.value = false

    // Enabling SSO switches the gate off the credential this browser used.
    // Continuing would just produce 401s, so hand over to the SSO login page.
    if (response.data.gate === 'sso') {
      localStorage.removeItem('super_token')
      await router.replace('/login')
      return
    }

    notice.value = {
      tone: 'success',
      text: secretStored.value
        ? 'Saved and applied.'
        : 'Saved. SSO is configured but disabled.',
    }
    await refreshLists()
  } catch (error: any) {
    const data = error?.response?.data
    errors.value = Array.isArray(data?.errors) ? data.errors : []
    if (!errors.value.length) notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    saving.value = false
  }
}

async function testConnection() {
  testing.value = true
  probe.value = null
  try {
    const response = await apiClient.post<SsoProbe>('/api/v1/auth/oidc/test')
    probe.value = response.data
  } catch (error) {
    probe.value = { ok: false, error: apiError(error) }
  } finally {
    testing.value = false
  }
}

async function disable() {
  disabling.value = true
  notice.value = null
  disableError.value = ''
  try {
    const response = await apiClient.post<{ revoked_sessions: number }>(
      '/api/v1/auth/oidc/disable',
    )
    showDisable.value = false
    notice.value = {
      tone: 'success',
      text: `SSO disabled. ${response.data.revoked_sessions} session(s) revoked.`,
    }
    await load()
  } catch (error) {
    disableError.value = apiError(error)
  } finally {
    disabling.value = false
  }
}

/**
 * The denied-sign-ins card is a supplementary view, so its fetch is
 * best-effort: an older daemon without the endpoint (or any transient
 * failure) just hides the card instead of failing the whole settings page.
 */
async function loadDenied() {
  try {
    const deniedResponse = await apiClient.get<{ identities: SsoDeniedIdentity[] }>(
      '/api/v1/auth/oidc/audit/denied',
      { params: { days: deniedDays.value } },
    )
    denied.value = deniedResponse.data.identities ?? []
  } catch {
    denied.value = []
  }
}

async function refreshLists() {
  const [sessionsResponse, auditResponse] = await Promise.all([
    apiClient.get<{ sessions: SsoSession[] }>('/api/v1/auth/oidc/sessions'),
    apiClient.get<{ events: SsoAuditEvent[]; total: number }>('/api/v1/auth/oidc/audit', {
      params: { page: auditPage.value, page_size: auditPageSize.value },
    }),
  ])
  sessions.value = sessionsResponse.data.sessions ?? []
  audit.value = auditResponse.data.events ?? []
  auditTotal.value = auditResponse.data.total ?? 0
  await loadDenied()
}

/** Pagination changes only refetch the audit list, not the whole page. */
async function changeAuditPage(page: number) {
  auditPage.value = page
  auditLoading.value = true
  try {
    const response = await apiClient.get<{ events: SsoAuditEvent[]; total: number }>(
      '/api/v1/auth/oidc/audit',
      { params: { page: auditPage.value, page_size: auditPageSize.value } },
    )
    audit.value = response.data.events ?? []
    auditTotal.value = response.data.total ?? 0
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    auditLoading.value = false
  }
}

async function changeAuditPageSize(size: number) {
  auditPageSize.value = size
  await changeAuditPage(1)
}

async function revoke(session: SsoSession) {
  try {
    await apiClient.delete(`/api/v1/auth/oidc/sessions/${session.id}`)
    await refreshLists()
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  }
}

async function copyUri(key: string, value: string) {
  try {
    await navigator.clipboard.writeText(value)
    copiedKey.value = key
    window.setTimeout(() => {
      if (copiedKey.value === key) copiedKey.value = ''
    }, 1500)
  } catch {
    // clipboard unavailable — the value stays selectable on screen
  }
}

function scrollToRules() {
  document.getElementById('role-rules')?.scrollIntoView({ block: 'start' })
}

function addRule() {
  rules.value.push({ sub: '', email: '', groups: '', role: 'viewer' })
}

function removeRule(index: number) {
  rules.value.splice(index, 1)
}

function moveRule(index: number, direction: -1 | 1) {
  const target = index + direction
  if (target < 0 || target >= rules.value.length) return
  const [rule] = rules.value.splice(index, 1)
  rules.value.splice(target, 0, rule)
}

onMounted(async () => {
  await load()
})
</script>

<template>
  <div class="page-stack">
    <div class="flex flex-col gap-1">
      <h1 class="text-xl font-bold tracking-tight">SSO</h1>
      <p class="text-sm text-muted-foreground">
        Single sign-on with
        <a
          :href="SIGNET_URL"
          target="_blank"
          rel="noopener noreferrer"
          class="font-medium text-foreground underline decoration-border underline-offset-2 transition-colors hover:decoration-foreground"
          >Signet</a
        >
        — our open-source identity platform, free and officially supported. Other OIDC providers
        are not officially supported or covered by the test matrix.
      </p>
    </div>
    <UiNotice v-if="notice" :tone="notice.tone">{{ notice.text }}</UiNotice>

    <div
      v-if="loading"
      class="rounded-2xl bg-card px-6 py-6 text-sm text-muted-foreground ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
    >
      Loading…
    </div>

    <template v-else>
      <!-- status strip: the gate, the enable switch, break-glass, and the way out -->
      <div
        class="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-2xl bg-card px-5 py-4 ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
      >
        <UiStatusChip :tone="gateTone">{{ gateLabel[gate] }}</UiStatusChip>
        <label class="inline-flex items-center gap-2 text-sm font-medium">
          <UiSwitch v-model="config.enabled" aria-label="Enable SSO" />
          Sign-in enabled
        </label>
        <span v-if="ssoConfigured" class="text-xs text-muted-foreground">
          configured {{ formatTime(view?.updated_at) }}
        </span>
        <UiStatusChip v-if="view?.break_glass" tone="neutral">break-glass secret set</UiStatusChip>
        <UiStatusChip v-else tone="warning">no break-glass secret</UiStatusChip>
        <div class="ml-auto">
          <UiButton
            type="button"
            variant="ghost"
            size="sm"
            class="text-destructive hover:bg-destructive/10"
            :disabled="!ssoConfigured || !config.enabled"
            @click="showDisable = true"
          >
            Disable SSO
          </UiButton>
        </div>
      </div>

      <!-- Signet: the recommended, officially supported identity provider.
           Expanded by default on a fresh install; auto-collapses once SSO is
           configured, and can be toggled manually at any time. -->
      <UiSection
        title="Supported provider: Signet"
        :description="
          guideOpen
            ? 'Signet is our open-source identity platform (SSO / OIDC). superd\'s SSO integration is built and verified end-to-end against it — free in every edition, no license required.'
            : 'Step-by-step setup and the Docker quick start — expand to view.'
        "
      >
        <template #actions>
          <UiButton
            v-if="guideOpen"
            type="button"
            variant="secondary"
            size="sm"
            @click="applySignetPreset"
          >
            <Sparkles class="h-3.5 w-3.5" />
            Use Signet preset
          </UiButton>
          <UiButton
            type="button"
            variant="ghost"
            size="sm"
            :title="guideOpen ? 'Hide Signet setup guide' : 'Show Signet setup guide'"
            @click="toggleGuide"
          >
            <ChevronUp v-if="guideOpen" class="h-4 w-4" />
            <ChevronDown v-else class="h-4 w-4" />
            {{ guideOpen ? 'Hide guide' : 'Show guide' }}
          </UiButton>
        </template>

        <div v-if="guideOpen" class="grid gap-5 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)]">
          <ol class="space-y-4 text-sm">
            <li class="flex gap-3">
              <span
                class="mt-0.5 flex h-5 w-5 flex-none items-center justify-center rounded-full bg-muted/60 text-[11px] font-semibold text-muted-foreground"
                >1</span
              >
              <div class="min-w-0">
                <p class="font-medium">Run Signet in Docker</p>
                <p class="mt-0.5 text-xs leading-snug text-muted-foreground">
                  Copy the snippet on the right. Open
                  <code class="font-mono">http://localhost:8443</code> — the first visit redirects
                  to <code class="font-mono">/setup</code>; create the administrator (email,
                  display name, password) and sign in.
                </p>
                <div class="mt-1.5 flex flex-wrap gap-x-3 gap-y-1 text-xs">
                  <a
                    :href="SIGNET_URL"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="inline-flex items-center gap-1 text-foreground/80 underline decoration-border underline-offset-2 hover:text-foreground"
                    >GitHub<ExternalLink class="h-3 w-3" /></a
                  >
                  <a
                    :href="SIGNET_RELEASES_URL"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="inline-flex items-center gap-1 text-foreground/80 underline decoration-border underline-offset-2 hover:text-foreground"
                    >Releases<ExternalLink class="h-3 w-3" /></a
                  >
                  <a
                    :href="SIGNET_DOCKER_URL"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="inline-flex items-center gap-1 text-foreground/80 underline decoration-border underline-offset-2 hover:text-foreground"
                    >Docker Hub<ExternalLink class="h-3 w-3" /></a
                  >
                </div>
              </div>
            </li>
            <li class="flex gap-3">
              <span
                class="mt-0.5 flex h-5 w-5 flex-none items-center justify-center rounded-full bg-muted/60 text-[11px] font-semibold text-muted-foreground"
                >2</span
              >
              <div class="min-w-0">
                <p class="font-medium">Set Signet's issuer</p>
                <p class="mt-0.5 text-xs leading-snug text-muted-foreground">
                  In Signet: <span class="font-medium text-foreground/80">Settings → Server
                  identity → Issuer</span> — the origin clients use to reach Signet (default
                  <code class="font-mono">http://localhost:8443</code>; use
                  <code class="font-mono">https://sso.example.com</code> in production) →
                  <span class="font-medium text-foreground/80">Save</span>. This must match the
                  Issuer URL below exactly.
                </p>
              </div>
            </li>
            <li class="flex gap-3">
              <span
                class="mt-0.5 flex h-5 w-5 flex-none items-center justify-center rounded-full bg-muted/60 text-[11px] font-semibold text-muted-foreground"
                >3</span
              >
              <div class="min-w-0">
                <p class="font-medium">Fill in Public base URL here</p>
                <p class="mt-0.5 text-xs leading-snug text-muted-foreground">
                  In <span class="font-medium text-foreground/80">Provider connection</span> below,
                  set <span class="font-medium text-foreground/80">Public base URL</span> to
                  super's origin (e.g. <code class="font-mono">https://super.example.com</code>) —
                  the three URIs below update automatically.
                </p>
              </div>
            </li>
            <li class="flex gap-3">
              <span
                class="mt-0.5 flex h-5 w-5 flex-none items-center justify-center rounded-full bg-muted/60 text-[11px] font-semibold text-muted-foreground"
                >4</span
              >
              <div class="min-w-0">
                <p class="font-medium">Register the client in Signet</p>
                <p class="mt-0.5 text-xs leading-snug text-muted-foreground">
                  In Signet: <span class="font-medium text-foreground/80">Applications → Register
                  Client</span> — expand <span class="font-medium text-foreground/80">Advanced
                  options</span> for the logout URIs, scopes, and IP restriction:
                </p>
                <ul class="mt-1 list-disc space-y-0.5 pl-4 text-xs leading-snug text-muted-foreground">
                  <li><span class="font-medium text-foreground/80">Client ID</span>: <code class="font-mono">super</code></li>
                  <li>
                    <span class="font-medium text-foreground/80">Redirect URIs</span>: paste
                    <span class="font-medium text-foreground/80">Callback</span> below
                  </li>
                  <li>
                    <span class="font-medium text-foreground/80">Post-logout Redirect URIs</span>:
                    paste <span class="font-medium text-foreground/80">Post-logout landing</span> below
                  </li>
                  <li>
                    <span class="font-medium text-foreground/80">Back-channel logout URI</span>:
                    paste <span class="font-medium text-foreground/80">Back-channel logout</span> below
                  </li>
                  <li>
                    <span class="font-medium text-foreground/80">Scopes</span>: <code class="font-mono">openid</code>,
                    <code class="font-mono">profile</code>, <code class="font-mono">email</code>,
                    <code class="font-mono">groups</code> (one per line) — must cover superd's
                    <span class="font-medium text-foreground/80">Scopes</span> below; drop
                    <code class="font-mono">groups</code> on both sides if you only use email/sub rules
                  </li>
                  <li>
                    <span class="font-medium text-foreground/80">Restrict by source IP</span>: off by
                    default — leave it off, or allow superd's egress IP/CIDR
                  </li>
                </ul>
                <p class="mt-1 text-xs leading-snug text-muted-foreground">
                  Click <span class="font-medium text-foreground/80">Register</span>, then copy the
                  <span class="font-medium text-foreground/80">Client secret</span> from the dialog
                  — it is shown only once.
                </p>
              </div>
            </li>
            <li class="flex gap-3">
              <span
                class="mt-0.5 flex h-5 w-5 flex-none items-center justify-center rounded-full bg-muted/60 text-[11px] font-semibold text-muted-foreground"
                >5</span
              >
              <div class="min-w-0">
                <p class="font-medium">Connect super and enable</p>
                <p class="mt-0.5 text-xs leading-snug text-muted-foreground">
                  Back here: enter <span class="font-medium text-foreground/80">Issuer URL</span>,
                  <span class="font-medium text-foreground/80">Client ID</span>
                  <code class="font-mono">super</code>, and
                  <span class="font-medium text-foreground/80">Client secret</span>
                  (<span class="font-medium text-foreground/80">Use Signet preset</span> fills
                  scopes <code class="font-mono">openid profile email groups</code>, groups claim,
                  and token endpoint auth). For the local <code class="font-mono">http://localhost:8443</code>
                  setup, also switch on <span class="font-medium text-foreground/80">Allow plain-http
                  issuer</span>. Add a role rule (e.g. Email = your Signet admin email →
                  Admin), click <span class="font-medium text-foreground/80">Test connection</span>,
                  then <span class="font-medium text-foreground/80">Save &amp; apply</span>.
                </p>
              </div>
            </li>
          </ol>

          <div class="flex min-w-0 flex-col gap-3">
            <div class="rounded-xl bg-muted/40 p-3">
              <div class="flex items-center justify-between gap-2">
                <p class="text-xs font-medium">Quick start · Docker</p>
                <UiButton
                  variant="outline"
                  size="sm"
                  class="h-7 w-[30px] px-0"
                  :class="copiedKey === 'snippet' ? 'text-success' : 'text-muted-foreground'"
                  :title="copiedKey === 'snippet' ? 'Copied' : 'Copy snippet'"
                  @click="copyUri('snippet', signetSnippet)"
                >
                  <Check v-if="copiedKey === 'snippet'" class="h-3.5 w-3.5" />
                  <Copy v-else class="h-3.5 w-3.5" />
                </UiButton>
              </div>
              <pre
                class="mt-2 overflow-x-auto whitespace-pre font-mono text-[11px] leading-relaxed text-muted-foreground"
              >{{ signetSnippet }}</pre>
            </div>

            <UiNotice tone="info" title="Docker networking note">
              Signet in Docker and superd on the host? If you switch on
              <span class="font-medium">Restrict by source IP</span>, superd's calls arrive from
              the Docker bridge gateway (e.g. <code class="font-mono">172.17.0.1</code>, or your
              custom network's gateway) — allowlist that address or leave the restriction off.
              Redirect URIs must match exactly; PKCE S256 is enforced automatically.
            </UiNotice>

            <div class="flex flex-wrap gap-x-3 gap-y-1 text-xs">
              <a
                :href="SUPER_SSO_DOC_URL"
                target="_blank"
                rel="noopener noreferrer"
                class="inline-flex items-center gap-1 text-muted-foreground underline decoration-border underline-offset-2 hover:text-foreground"
                ><BookOpen class="h-3 w-3" />Super SSO guide<ExternalLink class="h-3 w-3" /></a
              >
              <a
                :href="SIGNET_CLIENT_DOC_URL"
                target="_blank"
                rel="noopener noreferrer"
                class="inline-flex items-center gap-1 text-muted-foreground underline decoration-border underline-offset-2 hover:text-foreground"
                >Signet client integration<ExternalLink class="h-3 w-3" /></a
              >
            </div>
          </div>
        </div>
      </UiSection>

      <!-- enabled but the provider did not answer the last time we tried -->
      <UiNotice
        v-if="config.enabled && view?.active === false"
        tone="warning"
        :title="`Provider check failed ${formatTime(view?.active_at)}`"
      >
        {{ view?.active_detail || 'The last provider attempt failed.' }}
        Sign-in fails until the provider answers again — fix the connection, then run Test
        connection.
      </UiNotice>

      <!-- two-column composition: main column + 320px sidebar -->
      <div class="grid items-start gap-6 lg:grid-cols-[minmax(0,1fr)_320px]">
        <!-- main column -->
        <div class="flex min-w-0 flex-col gap-6">
          <UiSection
            title="Provider connection"
            description="Standard OIDC discovery — Signet is the only officially supported provider, verified end-to-end. The issuer must serve /.well-known/openid-configuration, and superd's scopes must be a subset of the client's allowed scopes."
          >
            <div class="grid gap-3 md:grid-cols-2">
              <UiField
                label="Issuer URL"
                required
                hint="Signet: the issuer from Settings → Server identity (https://sso.example.com · local Docker default http://localhost:8443) · no trailing slash"
              >
                <UiInput v-model="config.issuer" placeholder="https://sso.example.com" />
              </UiField>
              <UiField label="Client ID" required hint="Signet: the client ID you registered (e.g. super)">
                <UiInput v-model="config.client_id" placeholder="super" />
              </UiField>
              <UiField
                label="Public base URL"
                required
                hint="Origin only — the three URIs below derive from it and must match Signet exactly"
              >
                <UiInput v-model="config.public_base_url" placeholder="https://super.example.com" />
              </UiField>
              <UiField
                label="Scopes"
                hint="Space or comma separated · must include openid · must be allowed on the Signet client · add groups for group rules"
              >
                <UiInput v-model="config.scopes" placeholder="openid profile email groups" />
              </UiField>
              <UiField
                label="Groups claim"
                hint="ID-token claim holding group membership · Signet emits groups only when the groups scope is requested"
              >
                <UiInput v-model="config.groups_claim" placeholder="groups" />
              </UiField>
              <UiField label="Token endpoint auth" hint="Signet advertises both · client_secret_basic is the default">
                <select v-model="config.token_auth_method" class="field-control">
                  <option value="client_secret_basic">client_secret_basic</option>
                  <option value="client_secret_post">client_secret_post</option>
                </select>
              </UiField>
            </div>

            <!-- write-only secret: stored values are never echoed back -->
            <div class="mt-4 space-y-2">
              <UiField label="Client secret">
                <UiInput
                  v-if="secretStored && !replacingSecret"
                  type="password"
                  value="····························"
                  disabled
                />
                <UiInput
                  v-else
                  v-model="secret"
                  type="password"
                  autocomplete="new-password"
                  placeholder="Paste once — stored owner-only"
                />
              </UiField>
              <p class="text-xs text-muted-foreground">
                <template v-if="secretStored && !replacingSecret">
                  Stored in data/auth.db, never returned by the API. The previous value stays
                  valid for 15 minutes after a rotation.
                  <button
                    type="button"
                    class="underline hover:text-foreground"
                    @click="replacingSecret = true"
                  >
                    Replace secret
                  </button>
                </template>
                <template v-else-if="secretStored">
                  Leave blank to keep the current one.
                  <button
                    type="button"
                    class="underline hover:text-foreground"
                    @click="replacingSecret = false"
                  >
                    Cancel
                  </button>
                </template>
                <template v-else>No secret stored yet — SSO cannot be enabled without one.</template>
              </p>
            </div>

            <div class="mt-4 flex items-center justify-between gap-4 rounded-xl bg-muted/40 px-3 py-2">
              <div class="min-w-0">
                <p class="text-sm font-medium">Allow plain-http issuer</p>
                <p class="text-xs text-muted-foreground">
                  Only honored for loopback hosts — turn on for the Signet Docker quick start
                  (http://localhost:8443).
                </p>
              </div>
              <UiSwitch v-model="config.allow_insecure_issuer" aria-label="Allow plain-http issuer" />
            </div>

            <UiNotice v-if="errors.length" tone="danger" title="Configuration rejected" class="mt-4">
              <ul class="list-disc space-y-1 pl-4">
                <li v-for="error in errors" :key="error">{{ error }}</li>
              </ul>
            </UiNotice>

            <!-- probe result (persistent until the next test or save) -->
            <div v-if="probe" class="mt-4 rounded-xl p-4" :class="probe.ok ? 'bg-muted/40' : 'bg-destructive/10'">
              <template v-if="probe.ok">
                <p class="flex items-center gap-1.5 text-sm font-medium text-success">
                  <Check class="h-3.5 w-3.5" />
                  Discovery OK
                </p>
                <div class="mt-2 grid grid-cols-[110px_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1 text-xs">
                  <span class="text-muted-foreground">Issuer match</span>
                  <span>{{
                    probe.issuer_match
                      ? 'yes'
                      : `no — provider reports ${probe.discovered_issuer}`
                  }}</span>
                  <span class="text-muted-foreground">Token endpoint</span>
                  <span class="truncate font-mono" :title="probe.token_endpoint">{{
                    probe.token_endpoint
                  }}</span>
                  <span class="text-muted-foreground">End-session</span>
                  <span>
                    {{
                      probe.end_session_available
                        ? 'available — sign-out ends the provider session'
                        : 'not advertised — sign-out is local only'
                    }}
                  </span>
                  <span class="text-muted-foreground">Client auth</span>
                  <span class="font-mono">{{ probe.client_auth }}</span>
                </div>
              </template>
              <template v-else>
                <p class="text-sm font-medium">Discovery failed</p>
                <p class="mt-1 text-xs text-muted-foreground">{{ probe.error }}</p>
                <p class="mt-2 text-xs text-muted-foreground">
                  Using Signet? Check that the issuer URL is reachable from superd, the client is
                  enabled, and — if <span class="font-medium">Restrict by source IP</span> is on —
                  that superd's egress IP is allowed (with Signet in Docker it arrives from the
                  Docker bridge gateway).
                </p>
              </template>
            </div>

            <template #footer>
              <div class="flex flex-wrap items-center gap-3">
                <UiButton type="button" :disabled="saving" @click="save">
                  {{ saving ? 'Saving…' : 'Save & apply' }}
                </UiButton>
                <UiButton
                  type="button"
                  variant="secondary"
                  :disabled="testing || !ssoConfigured"
                  @click="testConnection"
                >
                  {{ testing ? 'Testing…' : 'Test connection' }}
                </UiButton>
                <p class="text-xs text-muted-foreground">
                  The enable switch applies on save and takes effect immediately.
                </p>
              </div>
            </template>
          </UiSection>

          <UiSection
            title="Register the client in Signet"
            description="Signet → Applications → Register Client. Other OIDC providers are not officially supported."
          >
            <div class="space-y-1">
              <div
                v-for="uri in registrationUris"
                :key="uri.key"
                class="-mx-2 flex items-center gap-3 rounded-lg px-2 py-2 transition-colors hover:bg-muted/40"
              >
                <div class="w-40 flex-none">
                  <p class="text-sm font-medium">{{ uri.label }}</p>
                  <p class="text-xs text-muted-foreground">{{ uri.what }}</p>
                </div>
                <code
                  class="min-w-0 flex-1 overflow-hidden overflow-ellipsis whitespace-nowrap rounded-xl bg-muted/40 px-2.5 py-1.5 font-mono text-xs"
                  :title="uri.value"
                >
                  {{ uri.value || 'available after the base URL is saved' }}
                </code>
                <UiButton
                  v-if="uri.value"
                  variant="outline"
                  size="sm"
                  class="w-[30px] px-0"
                  :class="copiedKey === uri.key ? 'text-success' : 'text-muted-foreground'"
                  :title="copiedKey === uri.key ? 'Copied' : 'Copy'"
                  @click="copyUri(uri.key, uri.value)"
                >
                  <Check v-if="copiedKey === uri.key" class="h-3.5 w-3.5" />
                  <Copy v-else class="h-3.5 w-3.5" />
                </UiButton>
              </div>
            </div>

            <p class="mt-2 text-xs text-muted-foreground">
              In Signet, the client secret is shown once at creation — paste it into this page
              right away. The client's allowed scopes must cover superd's
              <span class="font-medium">Scopes</span> above (Signet defaults to
              <code class="font-mono">openid profile email</code>; add
              <code class="font-mono">groups</code> on both sides for group-based role rules).
            </p>

            <details class="mt-2">
              <summary class="cursor-pointer text-xs text-muted-foreground hover:text-foreground">
                If a URL isn't registered
              </summary>
              <ul class="mt-2 list-disc space-y-1 pl-5 text-xs text-muted-foreground">
                <li>Callback missing → sign-in fails.</li>
                <li>
                  Back-channel missing → an IdP-side disable waits for the session's natural
                  expiry instead of revoking immediately.
                </li>
                <li>Landing missing → the browser stays on the provider page after sign-out.</li>
              </ul>
            </details>

            <p v-if="endSessionAvailable !== null" class="mt-3 text-xs text-muted-foreground">
              {{
                endSessionAvailable
                  ? 'The provider supports RP-initiated logout — Sign out ends its session too.'
                  : 'The provider does not advertise an end-session endpoint — Sign out clears the local session only.'
              }}
            </p>
            <p v-else class="mt-3 text-xs text-muted-foreground">
              Run Test connection to check whether sign-out can end the provider session.
            </p>
          </UiSection>
        </div>

        <!-- sidebar (320px) -->
        <div class="flex min-w-0 flex-col gap-6">
          <UiSection
            title="Access policy"
            description="How long sign-ins last, and who gets in."
          >
            <div class="space-y-3">
              <UiField label="Session lifetime (hours)">
                <UiInput v-model="sessionHours" type="number" />
              </UiField>
              <UiField label="Idle timeout (minutes)">
                <UiInput v-model="idleMinutes" type="number" />
              </UiField>

              <div class="rounded-xl bg-muted/40 p-3">
                <p class="text-sm font-medium">
                  {{ rules.length }} role rule{{ rules.length === 1 ? '' : 's' }}
                </p>
                <p class="mt-1 text-xs text-muted-foreground">
                  First match wins; an unmapped account cannot sign in. Both fields apply on
                  Save &amp; apply.
                </p>
                <button
                  type="button"
                  class="mt-2 text-xs font-medium underline hover:text-foreground"
                  @click="scrollToRules"
                >
                  Edit rules below
                </button>
              </div>
            </div>
          </UiSection>

          <UiSection
            title="Break-glass credential"
            description="The static secret behind the login form."
          >
            <div class="space-y-3">
              <div class="rounded-xl bg-muted/40 p-3">
                <p class="text-sm font-medium">{{ breakGlassLabel }}</p>
                <p class="mt-1 text-xs text-muted-foreground">
                  Authenticates as root/Admin — every request is allowed. Dormant once SSO owns
                  the gate; it is the way back in when the SSO store is unreadable.
                </p>
              </div>
              <p class="text-xs leading-snug text-muted-foreground">
                Rotation is a config-file operation: change
                <code class="font-mono">[server].auth_secret</code> in
                <code class="font-mono">conf/super.toml</code> and restart superd. If the SSO
                store cannot be read at startup, superd falls back to this secret — and refuses to
                start when it is missing.
              </p>
            </div>
          </UiSection>
        </div>
      </div>

      <UiSection
        title="Role rules"
        description="First match wins. No match rejects the login; email selectors require a verified address."
      >
        <div id="role-rules" class="scroll-mt-6">
          <div class="space-y-3">
            <div
              v-for="(rule, index) in rules"
              :key="index"
              class="rounded-xl bg-muted/40 p-3"
            >
              <div class="grid gap-3 md:grid-cols-12">
                <UiField label="Subject" class="md:col-span-4">
                  <UiInput v-model="rule.sub" placeholder="immutable sub" />
                </UiField>
                <UiField label="Email" class="md:col-span-3">
                  <UiInput v-model="rule.email" placeholder="requires verification" />
                </UiField>
                <UiField label="Groups (any of)" class="md:col-span-3">
                  <UiInput v-model="rule.groups" placeholder="admins, ops" />
                </UiField>
                <UiField label="Role" class="md:col-span-2">
                  <select v-model="rule.role" class="field-control">
                    <option value="viewer">Viewer</option>
                    <option value="operator">Operator</option>
                    <option value="admin">Admin</option>
                  </select>
                </UiField>
              </div>
              <div class="mt-2 flex items-center justify-end gap-1">
                <button
                  type="button"
                  class="inline-flex h-8 w-8 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted/40 hover:text-foreground disabled:opacity-30"
                  title="Move up"
                  :disabled="index === 0"
                  @click="moveRule(index, -1)"
                >
                  <ArrowUp class="h-4 w-4" />
                </button>
                <button
                  type="button"
                  class="inline-flex h-8 w-8 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted/40 hover:text-foreground disabled:opacity-30"
                  title="Move down"
                  :disabled="index === rules.length - 1"
                  @click="moveRule(index, 1)"
                >
                  <ArrowDown class="h-4 w-4" />
                </button>
                <button
                  type="button"
                  class="inline-flex h-8 w-8 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive"
                  title="Remove rule"
                  @click="removeRule(index)"
                >
                  <Trash2 class="h-4 w-4" />
                </button>
              </div>
            </div>
            <div>
              <UiButton type="button" variant="secondary" size="sm" @click="addRule">
                <Plus class="h-4 w-4" />
                Add rule
              </UiButton>
            </div>

            <!-- read-only view of who the rules rejected: fix the rule, no approve action -->
            <div v-if="denied.length" class="mt-6 border-t border-border/40 pt-5">
              <div class="flex items-baseline justify-between gap-3">
                <p class="text-sm font-medium">Recently denied sign-ins</p>
                <UiButton variant="ghost" size="sm" @click="refreshLists">Refresh</UiButton>
              </div>
              <p class="mt-1 text-xs text-muted-foreground">
                Identities the rules above rejected in the last {{ deniedDays }} days. To let one
                in, add or repair a rule — there is no per-person approve in OSS.
              </p>
              <table class="mt-3 w-full text-left text-xs">
                <thead>
                  <tr
                    class="border-b border-border/40 text-[11px] font-medium uppercase tracking-[0.04em] text-muted-foreground/80"
                  >
                    <th class="py-2 pr-3 font-medium">Identity</th>
                    <th class="py-2 pr-3 font-medium">Attempts</th>
                    <th class="py-2 pr-3 font-medium">Last attempt</th>
                    <th class="py-2 font-medium">Reason</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="row in pagedDenied"
                    :key="row.sub || row.email || ''"
                    class="border-b border-border/40 last:border-0"
                  >
                    <td class="py-2 pr-3">
                      {{ row.email || row.sub || '—' }}
                      <span
                        v-if="row.email && row.sub"
                        class="ml-1 font-mono text-muted-foreground"
                        >{{ shortSub(row.sub) }}</span
                      >
                    </td>
                    <td class="py-2 pr-3 tabular-nums">{{ row.attempts }}</td>
                    <td class="py-2 pr-3 text-muted-foreground">{{ formatTime(row.last_at) }}</td>
                    <td class="py-2 text-muted-foreground">{{ row.last_reason || '—' }}</td>
                  </tr>
                </tbody>
              </table>
              <BasePagination
                v-model:page="deniedPage"
                v-model:page-size="deniedPageSize"
                :total="denied.length"
                noun="identities"
                bare
                class="mt-3 border-t border-border/40 pt-3"
              />
            </div>
          </div>
        </div>
      </UiSection>

      <UiDataTable
        title="Sessions"
        description="Local sessions issued after an SSO login. Revocation is immediate; the provider's back-channel logout revokes by identity."
        :columns="sessionColumns"
        :rows-count="sessions.length"
        empty="No active sessions"
      >
        <tr
          v-for="session in pagedSessions"
          :key="session.id"
          class="border-b border-border/40 last:border-0 hover:bg-muted/40"
        >
          <td class="px-5 py-3">
            <p class="font-medium">{{ session.name || session.email || session.sub }}</p>
            <p class="text-xs text-muted-foreground">
              {{ session.email || 'no email' }} ·
              <span class="font-mono">{{ shortSub(session.sub) }}</span>
            </p>
          </td>
          <td class="px-5 py-3">
            <UiStatusChip :tone="session.role ? 'neutral' : 'danger'">
              {{ session.role || 'unmapped' }}
            </UiStatusChip>
          </td>
          <td class="px-5 py-3 text-xs text-muted-foreground">
            {{ formatTime(session.last_seen_at) }}
          </td>
          <td class="px-5 py-3 text-xs text-muted-foreground">
            {{ formatTime(session.expires_at) }}
          </td>
          <td class="px-5 py-3 text-right">
            <UiButton
              variant="ghost"
              size="sm"
              :disabled="session.current"
              @click="revoke(session)"
            >
              {{ session.current ? 'Current' : 'Revoke' }}
            </UiButton>
          </td>
        </tr>
        <template #footer>
          <BasePagination
            v-model:page="sessionPage"
            v-model:page-size="sessionPageSize"
            :total="sessions.length"
            noun="sessions"
            bare
          />
        </template>
      </UiDataTable>

      <UiDataTable
        title="Recent authentication events"
        description="Logins, denials, configuration changes, provider sign-outs, and revocations."
        :columns="auditColumns"
        :rows-count="audit.length"
        :loading="auditLoading && !audit.length"
        empty="No authentication events yet"
      >
        <tr
          v-for="event in audit"
          :key="`${event.at}-${event.kind}-${event.sub ?? ''}`"
          class="border-b border-border/40 last:border-0 hover:bg-muted/40"
        >
          <td class="px-5 py-3 whitespace-nowrap text-xs text-muted-foreground">
            {{ formatTime(event.at) }}
          </td>
          <td class="px-5 py-3">
            <UiStatusChip :tone="event.kind.includes('failure') || event.kind.includes('denied') ? 'danger' : event.kind.includes('success') ? 'success' : 'neutral'">
              {{ event.kind }}
            </UiStatusChip>
          </td>
          <td class="px-5 py-3 text-xs">
            {{ event.email || event.sub || '—' }}
          </td>
          <td class="px-5 py-3 text-xs text-muted-foreground">{{ event.ip || '—' }}</td>
          <td class="px-5 py-3 text-xs text-muted-foreground">{{ event.detail || '—' }}</td>
        </tr>
        <template #footer>
          <BasePagination
            :total="auditTotal"
            :page="auditPage"
            :page-size="auditPageSize"
            :disabled="auditLoading"
            noun="events"
            bare
            @update:page="changeAuditPage"
            @update:page-size="changeAuditPageSize"
          />
        </template>
      </UiDataTable>
    </template>

    <UiDialog
      :open="showDisable"
      @update:open="(value) => { showDisable = value; if (!value) disableError = '' }"
      title="Disable SSO?"
    >
      <template #description>
        All SSO sessions are revoked immediately. Users sign in with
        <code class="font-mono">[server].auth_secret</code> until SSO is enabled again.
      </template>
      <div class="mt-2 space-y-3">
        <p v-if="disableError" class="text-xs font-medium text-destructive">{{ disableError }}</p>
        <div class="flex items-center justify-end gap-2">
          <UiButton variant="secondary" @click="showDisable = false">Cancel</UiButton>
          <UiButton variant="destructive" :disabled="disabling" @click="disable">
            {{ disabling ? 'Disabling…' : 'Disable SSO' }}
          </UiButton>
        </div>
      </div>
    </UiDialog>

  </div>
</template>
