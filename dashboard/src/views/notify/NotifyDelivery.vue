<script setup lang="ts">
import apiClient from '@/api/client';
import { useAuthStore } from '@/stores/auth';
import UiBadge from '@/components/ui/UiBadge.vue';
import { alertDialog } from '@/lib/app-dialog';
import { ref, onMounted, onUnmounted, computed, inject, type Ref } from 'vue';
import {
  Bell, RefreshCw, ArrowUp, ArrowDown, Search, ChevronRight, Pencil, Check, X,
} from 'lucide-vue-next';
import {
  type NotificationConfig,
  type DeliveryRecord, type DeliveryStats, type DeliveryOutcome,
  TRIGGER_OPTIONS,
} from '@/types/notification';
import { format } from 'date-fns';
import type { NotifyHeaderAction } from './NotifyLayout.vue';

const EVENT_OPTIONS = TRIGGER_OPTIONS.filter(t => t.value !== '*');

type SortField = 'time' | 'outcome' | 'channel' | 'event' | 'program';

const headerAction = inject<Ref<NotifyHeaderAction>>('notifyHeaderAction');

const authStore = useAuthStore();
const canEdit = computed(() => authStore.canOperate);
const editingKeepDays = ref(false);
const keepDaysDraft = ref(14);
const savingKeepDays = ref(false);

const channels = ref<{ id: string; name: string }[]>([]);
const deliveryDb = ref('');

const deliveryLoading = ref(false);
const deliveries = ref<DeliveryRecord[]>([]);
const deliveryStats = ref<DeliveryStats>({ total: 0, ok: 0, fail: 0, cooldown: 0, inhibited: 0, keep_days: 14 });
const deliveryOutcome = ref<'' | DeliveryOutcome>('');
const deliveryChannelId = ref('');
const deliveryEventType = ref('');
const deliveryQ = ref('');
const deliveryPage = ref(1);
const deliveryPageSize = ref(20);
const expandedDeliveryId = ref<number | null>(null);

const sortField = ref<SortField>('time');
const sortDir = ref<'asc' | 'desc'>('desc');

const hasActiveFilters = computed(() =>
  !!(deliveryOutcome.value || deliveryChannelId.value || deliveryEventType.value || deliveryQ.value.trim()),
);

const totalPages = computed(() =>
  Math.max(1, Math.ceil((deliveryStats.value.total || 0) / deliveryPageSize.value)),
);

const rangeStart = computed(() =>
  deliveries.value.length ? (deliveryPage.value - 1) * deliveryPageSize.value + 1 : 0,
);

const rangeEnd = computed(() =>
  deliveries.value.length ? rangeStart.value + deliveries.value.length - 1 : 0,
);

function toggleSort(field: SortField) {
  if (sortField.value === field) {
    sortDir.value = sortDir.value === 'asc' ? 'desc' : 'asc';
  } else {
    sortField.value = field;
    sortDir.value = field === 'time' ? 'desc' : 'asc';
  }
  deliveryPage.value = 1;
  void fetchDeliveries();
}

async function fetchDeliveries() {
  deliveryLoading.value = true;
  try {
    const params = new URLSearchParams();
    params.set('limit', String(deliveryPageSize.value));
    params.set('offset', String((deliveryPage.value - 1) * deliveryPageSize.value));
    params.set('sort_by', sortField.value);
    params.set('order', sortDir.value);
    if (deliveryOutcome.value) params.set('outcome', deliveryOutcome.value);
    if (deliveryChannelId.value) params.set('channel_id', deliveryChannelId.value);
    if (deliveryEventType.value) params.set('event_type', deliveryEventType.value);
    if (deliveryQ.value.trim()) params.set('q', deliveryQ.value.trim());
    const [listRes, statsRes] = await Promise.all([
      apiClient.get<DeliveryRecord[]>(`/api/v1/system/notify/deliveries?${params}`),
      apiClient.get<DeliveryStats>('/api/v1/system/notify/deliveries/stats').catch(() => null),
    ]);
    deliveries.value = listRes.data || [];
    if (statsRes?.data) deliveryStats.value = statsRes.data;
  } catch (e) {
    console.error(e);
    deliveries.value = [];
  } finally {
    deliveryLoading.value = false;
  }
}

function applyDeliveryFilters() {
  deliveryPage.value = 1;
  void fetchDeliveries();
}

let searchTimer: ReturnType<typeof setTimeout> | undefined;
function onSearchInput() {
  if (searchTimer) clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    deliveryPage.value = 1;
    void fetchDeliveries();
  }, 300);
}

function toggleOutcomeFilter(outcome: '' | DeliveryOutcome) {
  deliveryOutcome.value = deliveryOutcome.value === outcome ? '' : outcome;
  deliveryPage.value = 1;
  void fetchDeliveries();
}

function clearDeliveryFilters() {
  deliveryOutcome.value = '';
  deliveryChannelId.value = '';
  deliveryEventType.value = '';
  deliveryQ.value = '';
  deliveryPage.value = 1;
  void fetchDeliveries();
}

function outcomePillClass(outcome: '' | DeliveryOutcome): string {
  const base = 'inline-flex h-7 items-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium transition-colors ';
  const active = deliveryOutcome.value === outcome;
  if (!active) {
    return base + 'border-transparent text-muted-foreground hover:bg-muted/50 hover:text-foreground';
  }
  switch (outcome) {
    case 'ok':
      return base + 'border-success/35 bg-card text-success shadow-[0_1px_2px_hsl(220_20%_20%/0.05)]';
    case 'fail':
      return base + 'border-destructive/35 bg-card text-destructive shadow-[0_1px_2px_hsl(220_20%_20%/0.05)]';
    case 'cooldown':
      return base + 'border-warning/40 bg-card text-warning shadow-[0_1px_2px_hsl(220_20%_20%/0.05)]';
    default:
      return base + 'border-border bg-card text-foreground shadow-[0_1px_2px_hsl(220_20%_20%/0.05)]';
  }
}

function outcomeLabel(o: DeliveryOutcome): string {
  switch (o) {
    case 'ok': return 'OK';
    case 'fail': return 'Fail';
    case 'cooldown': return 'Cooldown';
    case 'inhibited': return 'Inhibited';
    default: return o;
  }
}

function outcomeVariant(o: DeliveryOutcome): 'success' | 'destructive' | 'warning' | 'default' {
  switch (o) {
    case 'ok': return 'success';
    case 'fail': return 'destructive';
    case 'cooldown': return 'warning';
    default: return 'default';
  }
}

function eventLabel(type: string): string {
  const known = TRIGGER_OPTIONS.find((t) => t.value === type);
  if (known) return known.label;
  if (type === 'batch_summary') return 'Batch summary';
  if (type === 'notify_test') return 'Test webhook';
  return type;
}

function formatDeliveryTime(tsMs: number): string {
  return tsMs ? format(new Date(tsMs), 'MMM d, HH:mm:ss') : '—';
}

function httpLabel(row: DeliveryRecord): string {
  if (row.http_status != null) {
    return row.latency_ms != null ? `${row.http_status} · ${row.latency_ms}ms` : String(row.http_status);
  }
  if (row.latency_ms != null) return `${row.latency_ms}ms`;
  return '—';
}

function onPageSizeChange(e: Event) {
  deliveryPageSize.value = Number((e.target as HTMLSelectElement).value);
  deliveryPage.value = 1;
  void fetchDeliveries();
}

function startEditKeepDays() {
  keepDaysDraft.value = deliveryStats.value.keep_days ?? 14;
  editingKeepDays.value = true;
}

async function saveKeepDays() {
  const days = Number(keepDaysDraft.value);
  if (!Number.isInteger(days) || days < 0 || days > 3650) {
    await alertDialog('Retention must be a whole number between 0 and 3650 days (0 = never prune).', {
      title: 'Validation',
    });
    return;
  }
  savingKeepDays.value = true;
  try {
    const res = await apiClient.get<NotificationConfig>('/api/v1/system/notify');
    const cfg = res.data;
    await apiClient.put('/api/v1/system/notify', {
      channels: cfg.channels || [],
      inhibition_rules: cfg.inhibition_rules || [],
      delivery_keep_days: days,
      ...(cfg.delivery_db ? { delivery_db: cfg.delivery_db } : {}),
    });
    editingKeepDays.value = false;
    await fetchDeliveries();
  } catch (e: any) {
    await alertDialog(`Save failed: ${e.response?.data || e.message}`, {
      title: 'Save failed',
      variant: 'destructive',
    });
  } finally {
    savingKeepDays.value = false;
  }
}

onMounted(async () => {
  if (headerAction) headerAction.value = null;
  try {
    const cfgRes = await apiClient.get<NotificationConfig>('/api/v1/system/notify').catch(() => null);
    if (cfgRes?.data) {
      deliveryDb.value = cfgRes.data.delivery_db || '';
      if (cfgRes.data.channels) {
        channels.value = cfgRes.data.channels.map(ch => ({ id: ch.id, name: ch.name || ch.id.slice(0, 8) }));
      }
    }
  } catch (e) {
    console.error(e);
  }
  await fetchDeliveries();
});

onUnmounted(() => {
  if (searchTimer) clearTimeout(searchTimer);
  if (headerAction) headerAction.value = null;
});
</script>

<template>
  <div
    class="overflow-hidden rounded-2xl bg-card ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
  >
    <!-- Toolbar -->
    <div class="flex flex-wrap items-center justify-between gap-3 border-b border-border/40 px-5 py-3">
      <div class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
        <div class="relative min-w-[200px] max-w-[300px] flex-1">
          <Search class="w-3.5 h-3.5 absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground/60 pointer-events-none" />
          <input
            v-model="deliveryQ"
            type="search"
            placeholder="Search event, channel, program..."
            aria-label="Search deliveries"
            class="field-control field-control-sm !pl-8 !text-xs"
            @input="onSearchInput"
            @keydown.enter="applyDeliveryFilters"
          />
        </div>
        <select v-model="deliveryChannelId" aria-label="Filter by channel" class="field-control field-control-sm !w-auto !text-xs" @change="applyDeliveryFilters">
          <option value="">All channels</option>
          <option v-for="ch in channels" :key="ch.id" :value="ch.id">{{ ch.name }}</option>
        </select>
        <select v-model="deliveryEventType" aria-label="Filter by event" class="field-control field-control-sm !w-auto !text-xs" @change="applyDeliveryFilters">
          <option value="">All events</option>
          <option v-for="ev in EVENT_OPTIONS" :key="ev.value" :value="ev.value">{{ ev.label }}</option>
          <option value="batch_summary">Batch summary</option>
          <option value="notify_test">Test webhook</option>
        </select>
      </div>
      <div class="flex items-center gap-1.5">
        <button
          v-if="hasActiveFilters"
          type="button"
          class="h-8 rounded-lg px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
          @click="clearDeliveryFilters"
        >
          Clear
        </button>
        <button
          type="button"
          class="inline-flex h-8 w-8 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-50"
          :disabled="deliveryLoading"
          title="Refresh"
          aria-label="Refresh deliveries"
          @click="fetchDeliveries"
        >
          <RefreshCw class="w-4 h-4" :class="{ 'animate-spin': deliveryLoading }" />
        </button>
      </div>
    </div>

    <!-- Outcome filter pills -->
    <div class="flex flex-wrap items-center gap-2 border-b border-border/40 px-5 py-2.5" role="group" aria-label="Filter by outcome">
      <button
        type="button"
        :class="outcomePillClass('')"
        :aria-pressed="deliveryOutcome === ''"
        @click="toggleOutcomeFilter('')"
      >
        <span>All</span>
        <span class="font-semibold tabular-nums">{{ deliveryStats.total }}</span>
      </button>
      <button
        type="button"
        :class="outcomePillClass('ok')"
        :aria-pressed="deliveryOutcome === 'ok'"
        @click="toggleOutcomeFilter('ok')"
      >
        <span>OK</span>
        <span class="font-semibold tabular-nums">{{ deliveryStats.ok }}</span>
      </button>
      <button
        type="button"
        :class="outcomePillClass('fail')"
        :aria-pressed="deliveryOutcome === 'fail'"
        @click="toggleOutcomeFilter('fail')"
      >
        <span>Failed</span>
        <span class="font-semibold tabular-nums">{{ deliveryStats.fail }}</span>
      </button>
      <button
        type="button"
        :class="outcomePillClass('cooldown')"
        :aria-pressed="deliveryOutcome === 'cooldown'"
        @click="toggleOutcomeFilter('cooldown')"
      >
        <span>Cooldown</span>
        <span class="font-semibold tabular-nums">{{ deliveryStats.cooldown }}</span>
      </button>
      <button
        type="button"
        :class="outcomePillClass('inhibited')"
        :aria-pressed="deliveryOutcome === 'inhibited'"
        @click="toggleOutcomeFilter('inhibited')"
      >
        <span>Inhibited</span>
        <span class="font-semibold tabular-nums">{{ deliveryStats.inhibited }}</span>
      </button>
    </div>

    <!-- Table -->
    <div class="data-table-scroll">
      <table class="data-table min-w-[860px]">
        <thead>
          <tr>
            <th class="w-8 pr-0"></th>
            <th class="cursor-pointer select-none whitespace-nowrap" @click="toggleSort('time')">
              <span class="inline-flex items-center gap-1.5">
                Time
                <ArrowUp v-if="sortField === 'time' && sortDir === 'asc'" class="w-3 h-3" />
                <ArrowDown v-else-if="sortField === 'time' && sortDir === 'desc'" class="w-3 h-3" />
              </span>
            </th>
            <th class="cursor-pointer select-none whitespace-nowrap" @click="toggleSort('outcome')">
              <span class="inline-flex items-center gap-1.5">
                Outcome
                <ArrowUp v-if="sortField === 'outcome' && sortDir === 'asc'" class="w-3 h-3" />
                <ArrowDown v-else-if="sortField === 'outcome' && sortDir === 'desc'" class="w-3 h-3" />
              </span>
            </th>
            <th class="cursor-pointer select-none" @click="toggleSort('channel')">
              <span class="inline-flex items-center gap-1.5">
                Channel
                <ArrowUp v-if="sortField === 'channel' && sortDir === 'asc'" class="w-3 h-3" />
                <ArrowDown v-else-if="sortField === 'channel' && sortDir === 'desc'" class="w-3 h-3" />
              </span>
            </th>
            <th class="cursor-pointer select-none" @click="toggleSort('event')">
              <span class="inline-flex items-center gap-1.5">
                Event
                <ArrowUp v-if="sortField === 'event' && sortDir === 'asc'" class="w-3 h-3" />
                <ArrowDown v-else-if="sortField === 'event' && sortDir === 'desc'" class="w-3 h-3" />
              </span>
            </th>
            <th class="cursor-pointer select-none" @click="toggleSort('program')">
              <span class="inline-flex items-center gap-1.5">
                Program
                <ArrowUp v-if="sortField === 'program' && sortDir === 'asc'" class="w-3 h-3" />
                <ArrowDown v-else-if="sortField === 'program' && sortDir === 'desc'" class="w-3 h-3" />
              </span>
            </th>
            <th class="whitespace-nowrap">HTTP</th>
          </tr>
        </thead>
        <tbody>
          <template v-if="deliveryLoading && !deliveries.length">
            <tr class="!border-0">
              <td colspan="7" class="py-16 text-center">
                <span class="inline-block w-6 h-6 border-2 border-muted-foreground/30 border-t-foreground/50 rounded-full animate-spin"></span>
              </td>
            </tr>
          </template>

          <template v-else-if="!deliveries.length">
            <tr class="!border-0">
              <td colspan="7">
                <div class="flex flex-col items-center px-5 py-12 text-center">
                  <div class="mb-3 flex h-11 w-11 items-center justify-center rounded-2xl bg-muted text-muted-foreground/60">
                    <Bell class="w-5 h-5" />
                  </div>
                  <p class="text-sm font-medium text-foreground/80">No delivery records yet</p>
                  <p class="mt-1 max-w-sm text-xs text-muted-foreground">
                    Send a Test webhook or wait for a matching event. Success, failure, cooldown, and inhibition are stored here.
                  </p>
                </div>
              </td>
            </tr>
          </template>

          <template v-else>
            <template v-for="row in deliveries" :key="row.id">
              <tr
                class="clickable"
                :class="{ 'bg-muted/40': expandedDeliveryId === row.id }"
                @click="expandedDeliveryId = expandedDeliveryId === row.id ? null : row.id"
              >
                <td class="!pr-0">
                  <ChevronRight
                    class="w-3.5 h-3.5 text-muted-foreground/45 transition-transform"
                    :class="{ 'rotate-90': expandedDeliveryId === row.id }"
                  />
                </td>
                <td class="whitespace-nowrap font-mono text-xs tabular-nums text-muted-foreground">
                  {{ formatDeliveryTime(row.ts_ms) }}
                </td>
                <td class="whitespace-nowrap">
                  <UiBadge :variant="outcomeVariant(row.outcome)" size="sm">{{ outcomeLabel(row.outcome) }}</UiBadge>
                </td>
                <td>
                  <span v-if="row.channel_name" class="text-[13px] font-medium text-foreground/90" :title="row.channel_name">{{ row.channel_name }}</span>
                  <span v-else class="text-muted-foreground/30">—</span>
                </td>
                <td>
                  <span class="font-mono text-xs text-foreground/80" :title="eventLabel(row.event_type)">{{ row.event_type }}</span>
                </td>
                <td>
                  <span v-if="row.program_name" class="text-[13px] text-foreground/80" :title="row.program_name">{{ row.program_name }}</span>
                  <span v-else class="text-muted-foreground/30">—</span>
                </td>
                <td class="whitespace-nowrap font-mono text-xs tabular-nums text-muted-foreground">
                  {{ httpLabel(row) }}
                </td>
              </tr>

              <tr v-if="expandedDeliveryId === row.id" class="!cursor-default hover:!bg-transparent">
                <td colspan="7" class="!bg-muted/30 !px-5 !pb-3.5 !pt-0">
                  <div class="grid grid-cols-1 gap-x-5 gap-y-2.5 border-t border-border/40 pt-3 sm:grid-cols-3">
                    <div v-if="row.event_id">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Event ID</div>
                      <div class="mt-0.5 break-all font-mono text-xs text-foreground/85">{{ row.event_id }}</div>
                    </div>
                    <div v-if="row.program_id">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Program ID</div>
                      <div class="mt-0.5 break-all font-mono text-xs text-foreground/85">{{ row.program_id }}</div>
                    </div>
                    <div v-if="row.latency_ms != null">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Latency</div>
                      <div class="mt-0.5 font-mono text-xs tabular-nums text-foreground/85">{{ row.latency_ms }} ms</div>
                    </div>
                    <div v-if="row.channel_id">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Channel ID</div>
                      <div class="mt-0.5 break-all font-mono text-xs text-foreground/85">{{ row.channel_id }}</div>
                    </div>
                    <div v-if="row.channel_type">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Channel type</div>
                      <div class="mt-0.5 text-xs text-foreground/85">{{ row.channel_type }}</div>
                    </div>
                    <div v-if="row.http_status != null">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">HTTP status</div>
                      <div class="mt-0.5 font-mono text-xs tabular-nums text-foreground/85">{{ row.http_status }}</div>
                    </div>
                    <div v-if="row.detail" class="sm:col-span-3">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Detail</div>
                      <div class="mt-0.5 break-words text-xs text-muted-foreground">{{ row.detail }}</div>
                    </div>
                    <div v-if="row.error" class="sm:col-span-3">
                      <div class="text-[10.5px] font-medium uppercase tracking-[0.05em] text-muted-foreground/80">Error</div>
                      <div class="mt-0.5 whitespace-pre-wrap break-words text-xs text-destructive">{{ row.error }}</div>
                    </div>
                  </div>
                </td>
              </tr>
            </template>
          </template>
        </tbody>
      </table>
    </div>

    <!-- Footer -->
    <div v-if="deliveries.length" class="flex flex-wrap items-center justify-between gap-3 border-t border-border/40 px-5 py-2.5 text-xs text-muted-foreground">
      <span class="inline-flex flex-wrap items-center gap-1.5 tabular-nums">
        <span>Showing {{ rangeStart }}–{{ rangeEnd }} of {{ deliveryStats.total }} deliveries · kept for</span>
        <template v-if="editingKeepDays">
          <input
            v-model.number="keepDaysDraft"
            type="number"
            min="0"
            max="3650"
            aria-label="Delivery retention days"
            class="field-control field-control-sm !w-20 !text-xs"
            :disabled="savingKeepDays"
            @keydown.enter="saveKeepDays"
            @keydown.esc="editingKeepDays = false"
          />
          <span>days</span>
          <button
            type="button"
            class="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-35"
            :disabled="savingKeepDays"
            title="Save retention"
            aria-label="Save retention"
            @click="saveKeepDays"
          >
            <Check class="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            class="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-35"
            :disabled="savingKeepDays"
            title="Cancel"
            aria-label="Cancel"
            @click="editingKeepDays = false"
          >
            <X class="w-3.5 h-3.5" />
          </button>
        </template>
        <template v-else>
          <span>{{ deliveryStats.keep_days || '∞' }} days</span>
          <button
            v-if="canEdit"
            type="button"
            class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground"
            title="Edit retention"
            aria-label="Edit retention"
            @click="startEditKeepDays"
          >
            <Pencil class="w-3 h-3" />
          </button>
        </template>
      </span>
      <div class="flex items-center gap-1.5">
        <select
          :value="deliveryPageSize"
          aria-label="Rows per page"
          class="field-control field-control-sm !w-auto !text-xs"
          @change="onPageSizeChange"
        >
          <option :value="20">20 / page</option>
          <option :value="50">50 / page</option>
        </select>
        <button
          type="button"
          class="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-35"
          :disabled="deliveryPage <= 1 || deliveryLoading"
          aria-label="Previous page"
          @click="deliveryPage -= 1; fetchDeliveries()"
        >
          <ChevronRight class="w-3.5 h-3.5 rotate-180" />
        </button>
        <span class="px-1.5 tabular-nums">{{ deliveryPage }} / {{ totalPages }}</span>
        <button
          type="button"
          class="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground transition-colors hover:bg-muted/50 hover:text-foreground disabled:opacity-35"
          :disabled="deliveryPage >= totalPages || deliveries.length < deliveryPageSize || deliveryLoading"
          aria-label="Next page"
          @click="deliveryPage += 1; fetchDeliveries()"
        >
          <ChevronRight class="w-3.5 h-3.5" />
        </button>
      </div>
    </div>

    <!-- Storage location (file-managed) -->
    <div class="flex flex-wrap items-center gap-x-1.5 gap-y-1 border-t border-border/40 px-5 py-2.5 text-xs text-muted-foreground">
      <span>Database</span>
      <span class="break-all font-mono text-foreground/75">{{ deliveryDb || '—' }}</span>
      <span class="text-muted-foreground/70">· file-managed in conf/notify.toml</span>
    </div>
  </div>
</template>
