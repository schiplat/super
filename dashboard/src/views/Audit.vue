<script setup lang="ts">
/**
 * Audit stream (Settings → Audit, Admin only): browse and filter the
 * structured `audit.jsonl` stream, inspect single records, verify the hash
 * chain, and export filtered NDJSON.
 */
import { computed, onMounted, ref, watch } from 'vue'
import {
  Download,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  ShieldQuestion,
} from 'lucide-vue-next'
import apiClient from '@/api/client'
import BasePagination from '@/components/BasePagination.vue'
import UiButton from '@/components/ui/UiButton.vue'
import UiDataTable from '@/components/ui/UiDataTable.vue'
import type { DataColumn } from '@/types/ui'
import UiDialog from '@/components/ui/UiDialog.vue'
import UiInput from '@/components/ui/UiInput.vue'
import UiNotice from '@/components/ui/UiNotice.vue'
import UiStatusChip from '@/components/ui/UiStatusChip.vue'
import type {
  AuditQueryResponse,
  AuditRecord,
  AuditVerifyReport,
} from '@/types/audit'

const columns: DataColumn[] = [
  { key: 'time', label: 'Time', class: 'whitespace-nowrap' },
  { key: 'event', label: 'Event' },
  { key: 'outcome', label: 'Outcome' },
  { key: 'actor', label: 'Actor' },
  { key: 'detail', label: 'Action / detail' },
]

const RANGE_DAYS: Record<string, number> = {
  '24h': 1,
  '7d': 7,
  '30d': 30,
  '90d': 90,
  '180d': 180,
}

const records = ref<AuditRecord[]>([])
const total = ref(0)
const loading = ref(true)
const page = ref(1)
const pageSize = ref(50)

const q = ref('')
const event = ref('')
const outcome = ref('')
const range = ref('7d')
const nowSec = ref(Math.floor(Date.now() / 1000))

const verifyReport = ref<AuditVerifyReport | null>(null)
const verifying = ref(false)
const verifyError = ref('')
const exporting = ref(false)
const notice = ref<{ tone: 'info' | 'success' | 'warning' | 'danger'; text: string } | null>(
  null,
)

const detailOpen = ref(false)
const detailRecord = ref<AuditRecord | null>(null)

const detailJson = computed(() =>
  detailRecord.value ? JSON.stringify(detailRecord.value, null, 2) : '',
)

const verifyState = computed<'ok' | 'failed' | 'error' | 'loading'>(() => {
  if (verifying.value && !verifyReport.value) return 'loading'
  if (verifyError.value) return 'error'
  if (!verifyReport.value) return 'loading'
  return verifyReport.value.ok ? 'ok' : 'failed'
})

function apiError(error: any): string {
  const data = error?.response?.data
  if (Array.isArray(data?.errors) && data.errors.length) return data.errors.join('; ')
  return data?.message || data?.error || error?.message || 'Request failed'
}

function queryParams(includePaging: boolean): Record<string, string | number> {
  const params: Record<string, string | number> = {}
  if (range.value !== 'all') {
    const days = RANGE_DAYS[range.value] ?? 7
    params.from = nowSec.value - days * 86400
    params.to = nowSec.value
  }
  if (event.value) params.event = event.value
  if (outcome.value) params.outcome = outcome.value
  if (q.value.trim()) params.q = q.value.trim()
  if (includePaging) {
    params.limit = pageSize.value
    params.offset = (page.value - 1) * pageSize.value
  } else {
    params.limit = 50000
  }
  return params
}

async function loadRecords() {
  loading.value = true
  try {
    const response = await apiClient.get<AuditQueryResponse>('/api/v1/audit', {
      params: queryParams(true),
      timeout: 30000,
    })
    records.value = Array.isArray(response.data?.records) ? response.data.records : []
    total.value = Number(response.data?.total ?? 0)
  } catch (error) {
    records.value = []
    total.value = 0
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    loading.value = false
  }
}

async function loadVerify() {
  verifying.value = true
  verifyError.value = ''
  try {
    const response = await apiClient.get<AuditVerifyReport>('/api/v1/audit/verify', {
      timeout: 60000,
    })
    verifyReport.value = response.data
  } catch (error) {
    verifyError.value = apiError(error)
  } finally {
    verifying.value = false
  }
}

async function refresh() {
  nowSec.value = Math.floor(Date.now() / 1000)
  await Promise.all([loadRecords(), loadVerify()])
}

async function exportAudit() {
  exporting.value = true
  notice.value = null
  try {
    const response = await apiClient.get('/api/v1/audit/export', {
      params: queryParams(false),
      responseType: 'blob',
      timeout: 120000,
    })
    const blob = new Blob([response.data], { type: 'application/x-ndjson' })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = `super-audit-${new Date().toISOString().replace(/[:.]/g, '-')}.jsonl`
    document.body.appendChild(link)
    link.click()
    link.remove()
    URL.revokeObjectURL(url)
    const exported = response.headers?.['x-audit-exported']
    notice.value = {
      tone: 'success',
      text: exported ? `Exported ${exported} audit record(s).` : 'Audit export downloaded.',
    }
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    exporting.value = false
  }
}

function formatTime(ts?: string): string {
  if (!ts) return '—'
  const date = new Date(ts)
  return Number.isNaN(date.getTime()) ? ts : date.toLocaleString()
}

function outcomeTone(value?: string): 'neutral' | 'info' | 'success' | 'warning' | 'danger' {
  switch (value) {
    case 'success':
      return 'success'
    case 'denied':
    case 'failure':
    case 'error':
      return 'danger'
    case 'warning':
      return 'warning'
    case 'info':
      return 'info'
    default:
      return 'neutral'
  }
}

function actorPrimary(record: AuditRecord): string {
  if (record.actor?.name) return record.actor.name
  if (record.email) return record.email
  if (record.sub) return record.sub
  if (record.program) return record.program
  return '—'
}

function actorMeta(record: AuditRecord): string {
  if (record.actor) {
    return [record.actor.role, record.actor.credential].filter(Boolean).join(' · ')
  }
  if (record.program) return 'program'
  if (record.sub || record.email) return 'identity'
  return ''
}

function actionText(record: AuditRecord): string {
  if (record.method && record.path) return `${record.method} ${record.path}`
  if (record.detail) return record.detail
  if (record.rule) return record.rule
  return '—'
}

function actionMeta(record: AuditRecord): string {
  if (record.method && record.path) {
    return record.status !== undefined ? `HTTP ${record.status}` : ''
  }
  if (record.ip) return record.ip
  return ''
}

function openDetail(record: AuditRecord) {
  detailRecord.value = record
  detailOpen.value = true
}

let searchTimer: ReturnType<typeof setTimeout> | null = null
watch(q, () => {
  if (searchTimer) clearTimeout(searchTimer)
  searchTimer = setTimeout(() => {
    page.value = 1
    nowSec.value = Math.floor(Date.now() / 1000)
    void loadRecords()
  }, 250)
})

watch([event, outcome, range], () => {
  page.value = 1
  nowSec.value = Math.floor(Date.now() / 1000)
  void loadRecords()
})

watch([page, pageSize], () => {
  void loadRecords()
})

onMounted(() => {
  void refresh()
})
</script>

<template>
  <div class="page-stack">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <h1 class="text-xl font-bold tracking-tight">Audit</h1>
      <div class="flex items-center gap-2">
        <UiButton
          type="button"
          variant="outline"
          size="sm"
          :disabled="verifying || loading"
          @click="refresh"
        >
          <RefreshCw class="h-3.5 w-3.5" :class="{ 'animate-spin': loading || verifying }" />
          Refresh
        </UiButton>
        <UiButton type="button" size="sm" :disabled="exporting" @click="exportAudit">
          <Download class="h-3.5 w-3.5" />
          {{ exporting ? 'Exporting…' : 'Export' }}
        </UiButton>
      </div>
    </div>

    <UiNotice v-if="notice" :tone="notice.tone">{{ notice.text }}</UiNotice>

    <!-- Integrity strip: hash chain + HMAC verification -->
    <div
      class="rounded-2xl bg-card px-5 py-4 ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
    >
      <div class="flex flex-wrap items-center gap-3">
        <ShieldCheck v-if="verifyState === 'ok'" class="h-5 w-5 text-emerald-600" />
        <ShieldAlert
          v-else-if="verifyState === 'failed' || verifyState === 'error'"
          class="h-5 w-5 text-destructive"
        />
        <ShieldQuestion v-else class="h-5 w-5 text-muted-foreground" />
        <div class="min-w-0">
          <p class="text-sm font-semibold tracking-tight">Audit integrity</p>
          <p v-if="verifyError" class="text-xs text-destructive">{{ verifyError }}</p>
          <p v-else-if="verifyReport" class="text-xs text-muted-foreground">
            <template v-if="verifyReport.ok">
              {{ verifyReport.chained_records }} chained record(s) across
              {{ verifyReport.files }} file(s)
              <template v-if="verifyReport.skipped_legacy">
                · {{ verifyReport.skipped_legacy }} pre-chain skipped
              </template>
              <template v-if="verifyReport.head_seq">
                · head seq {{ verifyReport.head_seq }}
              </template>
              · {{ verifyReport.hmac_checked ? 'HMAC verified' : 'unkeyed chain' }}
            </template>
            <template v-else>
              {{ verifyReport.errors.length }} problem(s) found in the audit chain
            </template>
          </p>
          <p v-else class="text-xs text-muted-foreground">Checking the audit chain…</p>
        </div>
        <UiStatusChip
          class="ml-auto"
          :tone="
            verifyState === 'ok'
              ? 'success'
              : verifyState === 'failed' || verifyState === 'error'
                ? 'danger'
                : 'neutral'
          "
        >
          {{
            verifyState === 'ok'
              ? 'Chain intact'
              : verifyState === 'failed'
                ? 'Integrity failed'
                : verifyState === 'error'
                  ? 'Unavailable'
                  : 'Checking'
          }}
        </UiStatusChip>
      </div>
      <ul
        v-if="verifyReport && !verifyReport.ok && verifyReport.errors.length"
        class="mt-3 space-y-1 border-t border-border/40 pt-3 font-mono text-[11px] text-destructive"
      >
        <li v-for="(err, index) in verifyReport.errors.slice(0, 5)" :key="index">
          {{ err.file || 'audit' }}<template v-if="err.line">:{{ err.line }}</template>
          — {{ err.reason }}
        </li>
        <li v-if="verifyReport.errors.length > 5" class="text-muted-foreground">
          … and {{ verifyReport.errors.length - 5 }} more
        </li>
      </ul>
    </div>

    <UiDataTable
      :columns="columns"
      :rows-count="records.length"
      :loading="loading"
      :skeleton-rows="6"
      empty="No audit records match the current filters."
      empty-hint="Widen the time range or clear the event/outcome filters."
    >
      <template #toolbar>
        <div class="flex w-full flex-wrap items-center gap-2">
          <UiInput
            v-model="q"
            placeholder="Search records…"
            class="h-8 w-full min-w-[12rem] max-w-xs text-xs"
            aria-label="Search audit records"
          />
          <select v-model="event" class="field-control h-8 w-auto text-xs" aria-label="Event filter">
            <option value="">All events</option>
            <option value="http.request">Operations</option>
            <option value="auth.*">Authentication &amp; credentials</option>
            <option value="system.*">System lifecycle</option>
            <option value="audit.alert">Security alerts</option>
          </select>
          <select
            v-model="outcome"
            class="field-control h-8 w-auto text-xs"
            aria-label="Outcome filter"
          >
            <option value="">Any outcome</option>
            <option value="success">Success</option>
            <option value="failure">Failure</option>
            <option value="denied">Denied</option>
            <option value="info">Info</option>
            <option value="warning">Warning</option>
            <option value="error">Error</option>
          </select>
          <select v-model="range" class="field-control h-8 w-auto text-xs" aria-label="Time range">
            <option value="24h">Last 24 hours</option>
            <option value="7d">Last 7 days</option>
            <option value="30d">Last 30 days</option>
            <option value="90d">Last 90 days</option>
            <option value="180d">Last 180 days</option>
            <option value="all">All time</option>
          </select>
        </div>
      </template>

      <tr
        v-for="(record, index) in records"
        :key="record.seq ?? record.request_id ?? index"
        class="cursor-pointer border-b border-border/40 transition-colors last:border-0 hover:bg-muted/20"
        @click="openDetail(record)"
      >
        <td class="whitespace-nowrap px-5 py-2.5 text-xs text-muted-foreground">
          {{ formatTime(record.ts) }}
        </td>
        <td class="px-5 py-2.5">
          <span class="font-mono text-xs text-foreground">{{ record.event || '—' }}</span>
        </td>
        <td class="px-5 py-2.5">
          <UiStatusChip :tone="outcomeTone(record.outcome)">
            {{ record.outcome || '—' }}
          </UiStatusChip>
        </td>
        <td class="px-5 py-2.5">
          <div class="text-xs font-medium text-foreground">{{ actorPrimary(record) }}</div>
          <div v-if="actorMeta(record)" class="text-[11px] text-muted-foreground">
            {{ actorMeta(record) }}
          </div>
        </td>
        <td class="max-w-[28rem] px-5 py-2.5">
          <div class="truncate font-mono text-xs text-foreground" :title="actionText(record)">
            {{ actionText(record) }}
          </div>
          <div v-if="actionMeta(record)" class="text-[11px] text-muted-foreground">
            {{ actionMeta(record) }}
          </div>
        </td>
      </tr>

      <template #footer>
        <BasePagination
          v-model:page="page"
          v-model:page-size="pageSize"
          :total="total"
          :page-size-options="[25, 50, 100, 200]"
          :disabled="loading"
          noun="records"
          bare
        />
      </template>
    </UiDataTable>

    <UiDialog v-model:open="detailOpen" title="Audit record" size="lg">
      <template v-if="detailRecord">
        <div class="grid grid-cols-2 gap-x-4 gap-y-2 text-xs">
          <div>
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Time</p>
            <p class="text-foreground">{{ formatTime(detailRecord.ts) }}</p>
          </div>
          <div>
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Event</p>
            <p class="font-mono text-foreground">{{ detailRecord.event || '—' }}</p>
          </div>
          <div>
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Outcome</p>
            <UiStatusChip :tone="outcomeTone(detailRecord.outcome)">
              {{ detailRecord.outcome || '—' }}
            </UiStatusChip>
          </div>
          <div>
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Actor</p>
            <p class="text-foreground">
              {{ actorPrimary(detailRecord) }}
              <span v-if="actorMeta(detailRecord)" class="text-muted-foreground">
                ({{ actorMeta(detailRecord) }})
              </span>
            </p>
          </div>
          <div v-if="detailRecord.ip">
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">IP</p>
            <p class="font-mono text-foreground">{{ detailRecord.ip }}</p>
          </div>
          <div v-if="detailRecord.request_id">
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Request ID</p>
            <p class="break-all font-mono text-foreground">{{ detailRecord.request_id }}</p>
          </div>
          <div v-if="detailRecord.seq !== undefined">
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Sequence</p>
            <p class="font-mono text-foreground">#{{ detailRecord.seq }}</p>
          </div>
          <div v-if="detailRecord.detail">
            <p class="text-[11px] uppercase tracking-wide text-muted-foreground">Detail</p>
            <p class="break-words text-foreground">{{ detailRecord.detail }}</p>
          </div>
        </div>
        <pre
          class="mt-4 max-h-64 overflow-auto rounded-xl bg-muted/30 p-3 font-mono text-[11px] leading-relaxed text-foreground"
        >{{ detailJson }}</pre>
      </template>
    </UiDialog>
  </div>
</template>
