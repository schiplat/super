<script setup lang="ts">
/**
 * Named API tokens (Settings → API Tokens): create with an optional expiry
 * date, one-time plaintext reveal, immediate revocation, and renew (rotate
 * the secret in place). Every authenticated role may renew its own token; an
 * Admin may renew any token and retire the static break-glass secret once an
 * Admin token exists.
 */
import { computed, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { Check, Copy, Plus, RefreshCw } from 'lucide-vue-next'
import apiClient from '@/api/client'
import { useAuthStore } from '@/stores/auth'
import UiButton from '@/components/ui/UiButton.vue'
import UiDataTable from '@/components/ui/UiDataTable.vue'
import BasePagination from '@/components/BasePagination.vue'
import type { DataColumn } from '@/types/ui'
import UiDialog from '@/components/ui/UiDialog.vue'
import UiField from '@/components/ui/UiField.vue'
import UiInput from '@/components/ui/UiInput.vue'
import UiNotice from '@/components/ui/UiNotice.vue'
import UiStatusChip from '@/components/ui/UiStatusChip.vue'
import type { ApiTokenCreateResult, ApiTokenInfo, SsoRole } from '@/types/sso'

const authStore = useAuthStore()
const router = useRouter()
/** Renew is available to every role (Admin: any token; others: their own). */
const canRenew = computed(() => true)

const tokens = ref<ApiTokenInfo[]>([])
const loading = ref(true)

/** Client-side pagination for the token list (matches the Delivery table footer). */
const tokenPage = ref(1)
const tokenPageSize = ref(10)
const pagedTokens = computed(() => {
  const start = (tokenPage.value - 1) * tokenPageSize.value
  return tokens.value.slice(start, start + tokenPageSize.value)
})

watch(tokenPageSize, () => {
  tokenPage.value = 1
})

watch(
  () => tokens.value.length,
  (total) => {
    const totalPages = Math.max(1, Math.ceil(total / tokenPageSize.value))
    if (tokenPage.value > totalPages) tokenPage.value = totalPages
  },
)

const showCreateToken = ref(false)
const newTokenName = ref('')
const newTokenRole = ref<SsoRole>('viewer')
const newTokenPurpose = ref<'personal' | 'automation'>('personal')
/** Personal tokens default to a 90-day lifetime; never-expiring is opt-in. */
const DEFAULT_PERSONAL_TOKEN_TTL_DAYS = 90
const /** 'none' | 'date' */ expiryMode = ref<'none' | 'date'>('date')
const newTokenExpiryDate = ref('')
const creatingToken = ref(false)
const createTokenError = ref('')
const revealedToken = ref<ApiTokenCreateResult | null>(null)
const copiedKey = ref('')

/** Renew target: set on the first click, confirmed in the dialog. */
const renewTarget = ref<ApiTokenInfo | null>(null)
const renewing = ref(false)
/** Shown inside the renew dialog: a page-level notice would sit behind the modal. */
const renewError = ref('')

/** Role change target: updated in place, no secret re-distribution. */
const roleTarget = ref<ApiTokenInfo | null>(null)
const roleValue = ref<SsoRole>('viewer')
const changingRole = ref(false)
const roleError = ref('')

/** From /auth/status: drives the auth_secret banner and the empty-state hint. */
interface AuthStatusLite {
  auth_secret_disabled: boolean
  can_disable_auth_secret: boolean
  auth_secret_login_allowed: boolean
  has_admin_token: boolean
}
const authStatus = ref<AuthStatusLite | null>(null)
const disablingSecret = ref(false)

const notice = ref<{ tone: 'info' | 'success' | 'warning' | 'danger'; text: string } | null>(null)

const columns: DataColumn[] = [
  { key: 'name', label: 'Name' },
  { key: 'purpose', label: 'Purpose' },
  { key: 'prefix', label: 'Token' },
  { key: 'role', label: 'Role' },
  { key: 'expires', label: 'Expires' },
  { key: 'created', label: 'Created' },
  { key: 'used', label: 'Last used' },
  { key: 'actions', label: '', align: 'right' },
]

const emptyText = computed(
  () =>
    'No tokens yet — create a personal token for each local user, or an automation token for the CLI.',
)

/** True when this browser's session token IS the listed token. The prefix
 * shape differs by backend: the plugin stores the raw 6-char prefix, OSS
 * core stores the first 10 chars plus an ellipsis. */
function isCurrentSession(tokenPrefix: string): boolean {
  const sessionToken = localStorage.getItem('super_token') ?? ''
  if (!sessionToken || !tokenPrefix) return false
  return tokenPrefix.endsWith('…')
    ? sessionToken.startsWith(tokenPrefix.slice(0, -1))
    : sessionToken.startsWith(tokenPrefix)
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

function isExpired(token: ApiTokenInfo): boolean {
  return token.expires_at !== null && token.expires_at * 1000 < Date.now()
}

async function loadTokens() {
  loading.value = true
  try {
    const response = await apiClient.get<ApiTokenInfo[]>('/api/v1/auth/tokens')
    tokens.value = Array.isArray(response.data) ? response.data : []
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    loading.value = false
  }
}

/** Gate facts for the banner and empty-state hint — best-effort like the
 * SSO settings page: a 404 (no gate, loopback dev) must not fail the page. */
async function loadAuthStatus() {
  try {
    const response = await apiClient.get<AuthStatusLite>('/api/v1/auth/status')
    authStatus.value = {
      auth_secret_disabled: response.data?.auth_secret_disabled === true,
      can_disable_auth_secret: response.data?.can_disable_auth_secret === true,
      auth_secret_login_allowed: response.data?.auth_secret_login_allowed === true,
      has_admin_token: response.data?.has_admin_token === true,
    }
  } catch {
    authStatus.value = null
  }
}

/** Retire the static break-glass secret now that an Admin token exists
 * (revoking every Admin token re-enables it automatically). */
async function disableAuthSecret() {
  if (!authStatus.value?.can_disable_auth_secret || disablingSecret.value) return
  disablingSecret.value = true
  try {
    await apiClient.post('/api/v1/auth/secret/disable')
    await loadAuthStatus()
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    disablingSecret.value = false
  }
}

function openCreateToken() {
  newTokenName.value = ''
  newTokenRole.value = 'viewer'
  newTokenPurpose.value = 'personal'
  expiryMode.value = 'date'
  newTokenExpiryDate.value = isoDatePlusDays(DEFAULT_PERSONAL_TOKEN_TTL_DAYS)
  createTokenError.value = ''
  showCreateToken.value = true
}

/** Personal tokens default to 90 days; automation tokens stay flexible. */
watch(newTokenPurpose, (purpose) => {
  if (purpose === 'personal') {
    expiryMode.value = 'date'
    newTokenExpiryDate.value = isoDatePlusDays(DEFAULT_PERSONAL_TOKEN_TTL_DAYS)
  } else {
    expiryMode.value = 'none'
    newTokenExpiryDate.value = ''
  }
})

async function createToken() {
  const name = newTokenName.value.trim()
  if (!name) {
    createTokenError.value = 'A name is required.'
    return
  }
  let expiresAt: number | undefined
  if (expiryMode.value === 'date') {
    if (!newTokenExpiryDate.value) {
      createTokenError.value = 'Pick an expiry date, or switch back to “No expiry”.'
      return
    }
    // The token stays valid through the end of the picked day (local time).
    expiresAt = Math.floor(new Date(`${newTokenExpiryDate.value}T23:59:59`).getTime() / 1000)
    if (expiresAt * 1000 <= Date.now()) {
      createTokenError.value = 'The expiry date must be in the future.'
      return
    }
  }

  creatingToken.value = true
  createTokenError.value = ''
  try {
    const response = await apiClient.post<ApiTokenCreateResult>('/api/v1/auth/tokens', {
      name,
      role: newTokenRole.value,
      purpose: newTokenPurpose.value,
      ...(expiresAt ? { expires_at: expiresAt } : {}),
    })
    showCreateToken.value = false
    // The plaintext is shown exactly once, then never again.
    revealedToken.value = response.data
    await loadTokens()
  } catch (error) {
    createTokenError.value = apiError(error)
  } finally {
    creatingToken.value = false
  }
}

async function revokeToken(token: ApiTokenInfo) {
  try {
    await apiClient.delete(`/api/v1/auth/tokens/${token.id}`)
    await loadTokens()
    await loadAuthStatus()
    // Revoking the credential this browser is using kills the session —
    // land on the login page instead of a wall of 401s.
    if (isCurrentSession(token.token_prefix)) {
      localStorage.removeItem('super_token')
      await router.replace('/login')
    }
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  }
}

/** Rotate the secret in place (plugin-only): the old value dies instantly. */
async function renewToken() {
  if (!renewTarget.value || renewing.value) return
  const isSelf = isCurrentSession(renewTarget.value.token_prefix)
  renewing.value = true
  renewError.value = ''
  try {
    const response = await apiClient.post<ApiTokenCreateResult>(
      `/api/v1/auth/tokens/${renewTarget.value.id}/renew`,
    )
    renewTarget.value = null
    // The new plaintext is shown exactly once, like at creation.
    revealedToken.value = response.data
    if (isSelf) {
      // This browser's session credential was just rotated — swap it in so
      // the page keeps working instead of 401-ing on the dead secret.
      localStorage.setItem('super_token', response.data.token)
    }
    await loadTokens()
    await loadAuthStatus()
  } catch (error) {
    renewError.value = apiError(error)
  } finally {
    renewing.value = false
  }
}

function openRenewDialog(token: ApiTokenInfo) {
  renewError.value = ''
  renewTarget.value = token
}

function openRoleDialog(token: ApiTokenInfo) {
  roleError.value = ''
  roleTarget.value = token
  roleValue.value = token.role
}

async function changeRole() {
  if (!roleTarget.value || changingRole.value) return
  const target = roleTarget.value
  const isSelf = isCurrentSession(target.token_prefix)
  changingRole.value = true
  roleError.value = ''
  try {
    await apiClient.put(`/api/v1/auth/tokens/${target.id}`, { role: roleValue.value })
    roleTarget.value = null
    await loadTokens()
    await loadAuthStatus()
    // Changing your own token's role changes what this browser may do next.
    if (isSelf) await authStore.fetchProfile()
  } catch (error) {
    roleError.value = apiError(error)
  } finally {
    changingRole.value = false
  }
}

async function copyRevealedToken() {
  if (!revealedToken.value) return
  try {
    await navigator.clipboard.writeText(revealedToken.value.token)
    copiedKey.value = 'reveal'
    window.setTimeout(() => {
      if (copiedKey.value === 'reveal') copiedKey.value = ''
    }, 1500)
  } catch {
    // clipboard unavailable — the field stays selectable on screen
  }
}

/** Earliest pickable expiry date: today (the token would expire tonight). */
function todayIso(): string {
  return isoDatePlusDays(0)
}

function isoDatePlusDays(days: number): string {
  const date = new Date()
  date.setDate(date.getDate() + days)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
}

onMounted(() => {
  void loadTokens()
  void loadAuthStatus()
})
</script>

<template>
  <div class="page-stack">
    <h1 class="text-xl font-bold tracking-tight">API Tokens</h1>
    <UiNotice v-if="notice" :tone="notice.tone">{{ notice.text }}</UiNotice>

    <!-- Hardening banner: retire the static secret once an Admin token exists.
         Revoking every Admin token re-enables it. -->
    <UiNotice
      v-if="authStore.isAdmin && authStatus && !authStatus.auth_secret_disabled"
      tone="warning"
      title="Config auth_secret login is still enabled"
    >
      <p>
        Anyone with the secret in <code class="font-mono">super.toml</code> can sign in as Admin.
        Create an Admin API token first, then disable the config secret.
      </p>
      <p v-if="!authStatus.can_disable_auth_secret" class="mt-1 text-xs font-semibold opacity-80">
        Create at least one Admin API token to enable the switch.
      </p>
      <div class="mt-2">
        <UiButton
          type="button"
          size="sm"
          variant="secondary"
          :disabled="!authStatus.can_disable_auth_secret || disablingSecret"
          @click="disableAuthSecret"
        >
          Disable auth_secret
        </UiButton>
      </div>
    </UiNotice>
    <UiNotice
      v-else-if="authStatus?.auth_secret_disabled"
      tone="success"
      title="Config auth_secret is disabled for login"
    >
      Revoking every Admin API token re-enables it automatically.
    </UiNotice>

    <UiDataTable
      title="API tokens"
      description="Access tokens identify people and automation. With SSO off, a personal token is one person's sign-in credential (unique name, one per user); automation tokens are for the CLI and CI. Each token carries its own role; changes take effect immediately."
      :columns="columns"
      :rows-count="tokens.length"
      :loading="loading"
      :empty="emptyText"
    >
      <template #toolbar>
        <div class="flex flex-1 items-center justify-end gap-2">
          <UiButton type="button" size="sm" @click="openCreateToken">
            <Plus class="h-3.5 w-3.5" />
            New token
          </UiButton>
        </div>
      </template>
      <tr
        v-for="token in pagedTokens"
        :key="token.id"
        class="border-b border-border/40 last:border-0 hover:bg-muted/40"
        :class="isCurrentSession(token.token_prefix) ? 'bg-muted/40' : ''"
      >
        <td class="px-5 py-3">
          <div class="flex items-center gap-2">
            <p class="font-medium">{{ token.name }}</p>
            <UiStatusChip v-if="isCurrentSession(token.token_prefix)" tone="info">
              this session
            </UiStatusChip>
          </div>
        </td>
        <td class="px-5 py-3">
          <UiStatusChip :tone="token.purpose === 'personal' ? 'info' : 'neutral'">
            {{ token.purpose === 'personal' ? 'personal' : 'automation' }}
          </UiStatusChip>
        </td>
        <td class="px-5 py-3">
          <code class="font-mono text-xs text-muted-foreground">{{ token.token_prefix }}</code>
        </td>
        <td class="px-5 py-3">
          <UiStatusChip :tone="token.role === 'admin' ? 'success' : token.role === 'operator' ? 'info' : 'neutral'">
            {{ token.role }}
          </UiStatusChip>
        </td>
        <td class="px-5 py-3">
          <div class="flex items-center gap-2">
            <span class="text-xs text-muted-foreground">
              {{ token.expires_at ? formatTime(token.expires_at) : 'Never' }}
            </span>
            <UiStatusChip v-if="isExpired(token)" tone="danger">expired</UiStatusChip>
          </div>
        </td>
        <td class="px-5 py-3 text-xs text-muted-foreground">{{ formatTime(token.created_at) }}</td>
        <td class="px-5 py-3 text-xs text-muted-foreground">
          {{ token.last_used_at ? formatTime(token.last_used_at) : 'never' }}
        </td>
        <td class="px-5 py-3 text-right whitespace-nowrap">
          <UiButton
            variant="ghost"
            size="sm"
            title="Change role (applies immediately, same token)"
            @click="openRoleDialog(token)"
          >
            Role
          </UiButton>
          <UiButton
            v-if="canRenew && (authStore.isAdmin || isCurrentSession(token.token_prefix))"
            variant="ghost"
            size="sm"
            title="Rotate the secret (the old value stops working)"
            @click="openRenewDialog(token)"
          >
            <RefreshCw class="h-3.5 w-3.5" />
            Renew
          </UiButton>
          <UiButton
            variant="ghost"
            size="sm"
            class="text-destructive hover:bg-destructive/10"
            @click="revokeToken(token)"
          >
            Revoke
          </UiButton>
        </td>
      </tr>
      <template #footer>
        <BasePagination
          v-model:page="tokenPage"
          v-model:page-size="tokenPageSize"
          :total="tokens.length"
          noun="tokens"
          bare
        />
      </template>
    </UiDataTable>

    <UiDialog
      :open="showCreateToken"
      @update:open="(value) => (showCreateToken = value)"
      title="New token"
    >
      <template #description>
        {{
          newTokenPurpose === 'personal'
            ? 'A personal sign-in credential for one person. With SSO off, they sign in at the login page with this token; the name is their identity in the UI and audit log.'
            : 'A named credential for the CLI or CI. It authenticates with the role you pick here — grant the least that works.'
        }}
      </template>
      <div class="mt-2 space-y-3">
        <UiField label="Purpose">
          <div class="space-y-2">
            <label class="flex items-start gap-2 text-sm">
              <input v-model="newTokenPurpose" type="radio" value="personal" class="mt-0.5 accent-foreground" />
              <span>
                Personal sign-in
                <span class="block text-xs text-muted-foreground">
                  One per local user when SSO is off; signs in at the login page.
                </span>
              </span>
            </label>
            <label class="flex items-start gap-2 text-sm">
              <input v-model="newTokenPurpose" type="radio" value="automation" class="mt-0.5 accent-foreground" />
              <span>
                Automation
                <span class="block text-xs text-muted-foreground">
                  For the CLI, scripts and CI credentials.
                </span>
              </span>
            </label>
          </div>
        </UiField>
        <UiField
          label="Name"
          required
          :hint="
            newTokenPurpose === 'personal'
              ? 'Person name or email — shown as their identity; must be unique among live personal tokens.'
              : 'Letters, digits, \'.\', \'_\', \'-\' or \'@\''
          "
        >
          <UiInput
            v-model="newTokenName"
            :placeholder="newTokenPurpose === 'personal' ? 'alice@example.com' : 'ci-deploy'"
            @keyup.enter="createToken"
          />
        </UiField>
        <UiField label="Role">
          <select v-model="newTokenRole" class="field-control">
            <option value="viewer">Viewer — read-only</option>
            <option value="operator">Operator — read and manage programs</option>
            <option value="admin">Admin — everything, including tokens</option>
          </select>
        </UiField>
        <UiField
          label="Expiry"
          :hint="
            newTokenPurpose === 'personal'
              ? 'Personal tokens default to 90 days. Choose “No expiry” only when you really need a permanent credential.'
              : 'Automation tokens do not expire by default — pick a date for least privilege.'
          "
        >
          <div class="space-y-2">
            <label class="flex items-center gap-2 text-sm">
              <input v-model="expiryMode" type="radio" value="none" class="accent-foreground" />
              No expiry
            </label>
            <label class="flex items-center gap-2 text-sm">
              <input v-model="expiryMode" type="radio" value="date" class="accent-foreground" />
              Valid until
            </label>
            <input
              v-if="expiryMode === 'date'"
              v-model="newTokenExpiryDate"
              type="date"
              :min="todayIso()"
              class="field-control"
            />
          </div>
        </UiField>
        <p v-if="createTokenError" class="text-xs font-medium text-destructive">
          {{ createTokenError }}
        </p>
        <div class="flex items-center justify-end gap-2">
          <UiButton variant="secondary" @click="showCreateToken = false">Cancel</UiButton>
          <UiButton :disabled="creatingToken || !newTokenName.trim()" @click="createToken">
            {{ creatingToken ? 'Creating…' : 'Create token' }}
          </UiButton>
        </div>
      </div>
    </UiDialog>

    <!-- change role: applied in place, the secret stays the same -->
    <UiDialog
      :open="roleTarget !== null"
      @update:open="(value) => { if (!value) { roleTarget = null; roleError = '' } }"
      :title="`Change role for “${roleTarget?.name ?? ''}”`"
    >
      <template #description>
        The new role applies to the very next request; the token secret, name, purpose and
        expiry stay unchanged.
      </template>
      <div class="mt-2 space-y-3">
        <select v-model="roleValue" class="field-control">
          <option value="viewer">Viewer — read-only</option>
          <option value="operator">Operator — read and manage programs</option>
          <option value="admin">Admin — everything, including tokens</option>
        </select>
        <p
          v-if="roleTarget && isCurrentSession(roleTarget.token_prefix) && roleValue !== 'admin'"
          class="text-xs text-warning"
        >
          This is the token you are signed in with — lowering its role will reduce your access immediately.
        </p>
        <p v-if="roleError" class="text-xs font-medium text-destructive">{{ roleError }}</p>
        <div class="flex items-center justify-end gap-2">
          <UiButton variant="secondary" @click="roleTarget = null">Cancel</UiButton>
          <UiButton
            :disabled="changingRole || roleValue === roleTarget?.role"
            @click="changeRole"
          >
            {{ changingRole ? 'Saving…' : 'Change role' }}
          </UiButton>
        </div>
      </div>
    </UiDialog>

    <!-- renew confirm: rotation invalidates the current secret immediately -->
    <UiDialog
      :open="renewTarget !== null"
      @update:open="(value) => { if (!value) { renewTarget = null; renewError = '' } }"
      title="Renew token?"
    >
      <template #description>
        The secret of <strong>{{ renewTarget?.name }}</strong> is replaced and the current value
        stops working immediately — update the CLI or automation that uses it. The name, role and
        expiry are unchanged.
      </template>
      <div class="mt-2 space-y-3">
        <p v-if="renewError" class="text-xs font-medium text-destructive">{{ renewError }}</p>
        <div class="flex items-center justify-end gap-2">
          <UiButton variant="secondary" @click="renewTarget = null">Cancel</UiButton>
          <UiButton :disabled="renewing" @click="renewToken">
            {{ renewing ? 'Renewing…' : 'Renew token' }}
          </UiButton>
        </div>
      </div>
    </UiDialog>

    <!-- one-time reveal: this plaintext is never retrievable again -->
    <UiDialog
      :open="revealedToken !== null"
      @update:open="(value) => { if (!value) revealedToken = null }"
      :title="`Token “${revealedToken?.record.name ?? ''}”`"
    >
      <template #description>
        Copy it now — it will not be shown again. Only the prefix identifies the token after
        this dialog closes.
      </template>
      <div class="mt-2 space-y-3">
        <div class="flex items-center gap-2 rounded-xl bg-muted/40 px-3 py-2">
          <code class="min-w-0 flex-1 truncate font-mono text-xs">{{ revealedToken?.token }}</code>
          <UiButton
            type="button"
            variant="secondary"
            size="sm"
            :class="copiedKey === 'reveal' ? 'text-success' : 'text-muted-foreground'"
            @click="copyRevealedToken"
          >
            <Check v-if="copiedKey === 'reveal'" class="h-3.5 w-3.5" />
            <Copy v-else class="h-3.5 w-3.5" />
            {{ copiedKey === 'reveal' ? 'Copied' : 'Copy' }}
          </UiButton>
        </div>
        <p class="text-xs text-muted-foreground">
          Use it as <code class="font-mono">Authorization: Bearer su_…</code>, or sign in with it
          at the login page. It can also be saved with <code class="font-mono">super login su_…</code>.
        </p>
        <div class="flex justify-end">
          <UiButton @click="revealedToken = null">Done</UiButton>
        </div>
      </div>
    </UiDialog>
  </div>
</template>
