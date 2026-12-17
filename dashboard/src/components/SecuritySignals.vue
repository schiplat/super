<script setup lang="ts">
/**
 * Overview "Security signals" card.
 *
 * Viewer-safe summary of recent audit alerts. Data comes from the derived
 * `audit_alert` rows mirrored into the event history by core (rule id + summary
 * only — no actor/IP/detail), so it never touches the Admin-only, sensitive
 * `/api/v1/audit` stream. This is a health signal, not a compliance claim.
 */
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { ShieldAlert } from 'lucide-vue-next'
import apiClient from '@/api/client'
import { API_PATHS } from '@/api/paths'
import UiButton from '@/components/ui/UiButton.vue'
import UiSection from '@/components/ui/UiSection.vue'
import UiStatusChip from '@/components/ui/UiStatusChip.vue'
import { useAuthStore } from '@/stores/auth'
import type { ProgramEventRecord } from '@/types'

const router = useRouter()
const auth = useAuthStore()

const WINDOW_SECS = 24 * 3600

/** Stable rule ids emitted by core, grouped into human-facing signal buckets. */
const RULE_GROUPS: { key: string; label: string; rules: string[] }[] = [
  { key: 'failed_logins', label: 'Failed logins', rules: ['failed_login_threshold'] },
  { key: 'denied', label: 'Denied requests', rules: ['denied_spike'] },
  {
    key: 'tokens',
    label: 'Token changes',
    rules: ['token_created', 'token_role_changed', 'token_revoked', 'token_renewed'],
  },
  {
    key: 'auth_config',
    label: 'Auth / SSO changes',
    rules: ['auth_secret_disabled', 'sso_config_changed'],
  },
]

const loading = ref(true)
const error = ref('')
const alerts = ref<ProgramEventRecord[]>([])

/** Parse the `rule|summary` msg prefix written by core. */
function parseAlert(event: ProgramEventRecord): { rule: string; summary: string } {
  const raw = event.msg || ''
  const sep = raw.indexOf('|')
  if (sep === -1) return { rule: raw, summary: '' }
  return { rule: raw.slice(0, sep), summary: raw.slice(sep + 1) }
}

const counts = computed(() => {
  const byRule = new Map<string, number>()
  for (const alert of alerts.value) {
    const { rule } = parseAlert(alert)
    byRule.set(rule, (byRule.get(rule) ?? 0) + 1)
  }
  return RULE_GROUPS.map((group) => ({
    ...group,
    count: group.rules.reduce((sum, rule) => sum + (byRule.get(rule) ?? 0), 0),
  }))
})

const total = computed(() => alerts.value.length)

const attention = computed(() => {
  if (!alerts.value.length) return null
  const latest = alerts.value[0]
  const { rule, summary } = parseAlert(latest)
  const group = RULE_GROUPS.find((g) => g.rules.includes(rule))
  const label = group?.label ?? rule
  return { label, summary: summary || 'Security alert raised.' }
})

function openDetails() {
  if (auth.isAdmin) {
    void router.push('/settings/audit')
  } else {
    void router.push({ path: '/events', query: { event_type: 'audit_alert' } })
  }
}

onMounted(async () => {
  try {
    const response = await apiClient.get<ProgramEventRecord[]>(API_PATHS.EVENT_HISTORY.QUERY, {
      params: {
        event_type: 'audit_alert',
        from: Math.floor(Date.now() / 1000) - WINDOW_SECS,
        order: 'desc',
        limit: 500,
      },
    })
    alerts.value = response.data ?? []
  } catch (e: any) {
    error.value = e.response?.data?.message || 'Could not load security signals.'
  } finally {
    loading.value = false
  }
})
</script>

<template>
  <UiSection title="Security signals" description="Audit alerts in the last 24 hours." class="shrink-0">
    <template #actions>
      <UiButton variant="ghost" size="sm" @click="openDetails">
        {{ auth.isAdmin ? 'Audit trail' : 'All alerts' }}
      </UiButton>
    </template>

    <div v-if="loading" class="grid grid-cols-2 gap-3 sm:grid-cols-4">
      <div v-for="row in 4" :key="row" class="h-14 animate-pulse rounded-xl bg-muted/40"></div>
    </div>
    <p v-else-if="error" class="text-sm text-destructive">{{ error }}</p>
    <template v-else-if="total">
      <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <div v-for="group in counts" :key="group.key" class="rounded-xl bg-muted/50 px-3 py-2.5">
          <p class="text-xs text-muted-foreground">{{ group.label }}</p>
          <p class="mt-1 text-2xl font-semibold tabular-nums" :class="group.count ? 'text-warning' : ''">
            {{ group.count }}
          </p>
        </div>
      </div>
      <div v-if="attention" class="mt-4 flex items-center gap-3 rounded-xl border border-border/60 px-3 py-2.5">
        <UiStatusChip tone="warning">Attention</UiStatusChip>
        <span class="min-w-0 flex-1 truncate text-xs text-muted-foreground" :title="attention.summary">
          {{ attention.summary }}
        </span>
        <ShieldAlert class="h-4 w-4 shrink-0 text-muted-foreground/50" />
      </div>
    </template>
    <div v-else class="flex items-center gap-2 rounded-xl bg-muted/40 px-3 py-3">
      <span class="text-sm text-muted-foreground">No security alerts in the last 24h.</span>
    </div>

    <p class="mt-3 text-[11px] text-muted-foreground/70">
      Derived from audit alerts · not a compliance status
    </p>
  </UiSection>
</template>
