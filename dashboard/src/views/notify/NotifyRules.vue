<script setup lang="ts">
import apiClient from '@/api/client';
import { useAuthStore } from '@/stores/auth';
import BasePagination from '@/components/BasePagination.vue'
import UiButton from '@/components/ui/UiButton.vue';
import UiDialog from '@/components/ui/UiDialog.vue';
import { alertDialog, confirmDialog } from '@/lib/app-dialog';
import { ref, onMounted, onUnmounted, computed, inject, watch, type Ref } from 'vue';
import {
  Trash2, Pencil, Shield, ExternalLink, ArrowRight, Plus, Search, AlertTriangle, Lock,
} from 'lucide-vue-next';
import {
  type NotificationConfig, type InhibitionRule,
  TRIGGER_OPTIONS,
} from '@/types/notification';
import { v4 as uuidv4 } from 'uuid';
import type { NotifyCounts, NotifyHeaderAction } from './NotifyLayout.vue';

const EVENT_OPTIONS = TRIGGER_OPTIONS.filter(t => t.value !== '*');
const DURATION_PRESETS = [60, 300, 900, 1800];

const authStore = useAuthStore();
const canEdit = computed(() => authStore.canOperate);
const headerAction = inject<Ref<NotifyHeaderAction>>('notifyHeaderAction');
const counts = inject<NotifyCounts | null>('notifyCounts', null);

const loading = ref(false);
const saving = ref(false);
const modalOpen = ref(false);
const modalMode = ref<'create' | 'edit'>('create');
const editingIndex = ref(-1);
const search = ref('');

const config = ref<NotificationConfig>({ channels: [], inhibition_rules: [] });
const form = ref<InhibitionRule>(blankRule());

const inhibitionRules = computed(() => config.value.inhibition_rules || []);

function blankRule(): InhibitionRule {
  return {
    id: uuidv4(),
    sources: ['process_fatal'],
    targets: ['process_backoff'],
    match_on: ['program_name'],
    ttl_secs: 300,
  };
}

function eventLabel(value: string): string {
  return EVENT_OPTIONS.find(o => o.value === value)?.label ?? value;
}

function shortEventLabel(value: string): string {
  return eventLabel(value)
    .replace(/^Process /, '')
    .replace(/^System /, '')
    .replace(' / Crash', '')
    .replace(' (Backoff)', '');
}

function formatMuteDuration(secs: number): string {
  if (!secs || secs < 60) return `${secs || 0}s`;
  const m = Math.round(secs / 60);
  return secs % 60 === 0 ? `${m} min` : `${secs}s`;
}

function scopeLabel(rule: InhibitionRule): string {
  const fields = rule.match_on || [];
  if (!fields.length || fields.includes('program_name')) return 'Same program';
  return fields.join(', ');
}

const filteredRules = computed(() => {
  const q = search.value.trim().toLowerCase();
  return inhibitionRules.value
    .map((rule, index) => ({ rule, index }))
    .filter(({ rule }) => {
      if (!q) return true;
      const haystack = [
        ...rule.sources.map(eventLabel),
        ...rule.targets.map(eventLabel),
        `${rule.ttl_secs}s`,
        formatMuteDuration(rule.ttl_secs),
      ].join(' ').toLowerCase();
      return haystack.includes(q);
    });
});

const rulePage = ref(1);
const rulePageSize = ref(10);
const pagedRules = computed(() => {
  const start = (rulePage.value - 1) * rulePageSize.value;
  return filteredRules.value.slice(start, start + rulePageSize.value);
});

watch([search, rulePageSize], () => {
  rulePage.value = 1;
});
watch(() => filteredRules.value.length, (len) => {
  const max = Math.max(1, Math.ceil(len / rulePageSize.value));
  if (rulePage.value > max) rulePage.value = max;
});

const ruleHasOverlap = computed(() => form.value.sources.some(s => form.value.targets.includes(s)));

function syncCounts() {
  if (!counts) return;
  counts.webhooks = config.value.channels?.length ?? 0;
  counts.rules = inhibitionRules.value.length;
}

async function fetchConfig(showSpinner: boolean) {
  if (showSpinner) loading.value = true;
  try {
    const res = await apiClient.get<NotificationConfig>('/api/v1/system/notify');
    config.value = {
      ...res.data,
      channels: res.data.channels || [],
      inhibition_rules: res.data.inhibition_rules || [],
    };
    syncCounts();
  } catch (e) {
    console.error(e);
    await alertDialog('Failed to load notification config', {
      title: 'Load failed',
      variant: 'destructive',
    });
  } finally {
    if (showSpinner) loading.value = false;
  }
}

// React to the profile loading after mount (hard refresh): setting the header
// action once in onMounted would leave the button missing for Admin/Operator.
let ownedHeaderAction: NotifyHeaderAction = null;
watch(
  canEdit,
  (editable) => {
    if (!headerAction) return;
    ownedHeaderAction = editable ? { label: 'New Rule', onClick: openCreate } : null;
    headerAction.value = ownedHeaderAction;
  },
  { immediate: true },
);

onMounted(async () => {
  await fetchConfig(true);
});

onUnmounted(() => {
  // Only clear our own action: when switching tabs the next page may install
  // its action before this component's unmount runs.
  if (headerAction && headerAction.value === ownedHeaderAction) {
    headerAction.value = null;
  }
});

// ---------------------------------------------------------------- modal

function openCreate() {
  if (!authStore.canOperate) return;
  form.value = blankRule();
  modalMode.value = 'create';
  editingIndex.value = -1;
  modalOpen.value = true;
}

function openSuggested() {
  if (!authStore.canOperate) return;
  form.value = blankRule();
  modalMode.value = 'create';
  editingIndex.value = -1;
  modalOpen.value = true;
}

function openEdit(rule: InhibitionRule, index: number) {
  if (!authStore.canOperate) return;
  form.value = JSON.parse(JSON.stringify(rule));
  if (!form.value.match_on?.length) form.value.match_on = ['program_name'];
  modalMode.value = 'edit';
  editingIndex.value = index;
  modalOpen.value = true;
}

function toggleEvent(side: 'sources' | 'targets', value: string, checked: boolean) {
  const list = side === 'sources' ? form.value.sources : form.value.targets;
  if (checked) {
    if (!list.includes(value)) list.push(value);
  } else {
    const i = list.indexOf(value);
    if (i >= 0) list.splice(i, 1);
  }
}

function setDuration(secs: number) {
  form.value.ttl_secs = secs;
}

async function saveRule() {
  if (!authStore.canOperate) return;
  if (!form.value.sources.length || !form.value.targets.length) {
    await alertDialog('Pick at least one event on each side (When / Mute targets).', { title: 'Validation' });
    return;
  }
  if (!form.value.ttl_secs || form.value.ttl_secs < 30) {
    await alertDialog('Duration must be at least 30 seconds.', { title: 'Validation' });
    return;
  }
  const nextRule: InhibitionRule = {
    ...JSON.parse(JSON.stringify(form.value)),
    match_on: form.value.match_on?.length ? form.value.match_on : ['program_name'],
  };
  const updated = [...inhibitionRules.value];
  if (modalMode.value === 'edit' && editingIndex.value >= 0) {
    updated[editingIndex.value] = nextRule;
  } else {
    updated.push(nextRule);
  }
  saving.value = true;
  try {
    await apiClient.put('/api/v1/system/notify', {
      channels: config.value.channels,
      inhibition_rules: updated,
      ...(config.value.delivery_keep_days != null ? { delivery_keep_days: config.value.delivery_keep_days } : {}),
      ...(config.value.delivery_db != null ? { delivery_db: config.value.delivery_db } : {}),
    });
    modalOpen.value = false;
    await fetchConfig(false);
    await alertDialog('Inhibition rule saved!', { title: 'Saved' });
  } catch (e: any) {
    await alertDialog(`Save rules failed: ${e.response?.data || e.message}`, {
      title: 'Save failed',
      variant: 'destructive',
    });
  } finally {
    saving.value = false;
  }
}

async function removeRule(rule: InhibitionRule, index: number) {
  if (!authStore.canOperate) return;
  const ok = await confirmDialog(`Delete inhibition rule ${index + 1}? This cannot be undone.`, {
    title: 'Delete rule',
    confirmLabel: 'Delete',
    variant: 'destructive',
  });
  if (!ok) return;
  try {
    await apiClient.put('/api/v1/system/notify', {
      channels: config.value.channels,
      inhibition_rules: inhibitionRules.value.filter((_, i) => i !== index),
      ...(config.value.delivery_keep_days != null ? { delivery_keep_days: config.value.delivery_keep_days } : {}),
      ...(config.value.delivery_db != null ? { delivery_db: config.value.delivery_db } : {}),
    });
    await fetchConfig(false);
  } catch (e: any) {
    await alertDialog(`Delete failed: ${e.response?.data || e.message}`, {
      title: 'Delete failed',
      variant: 'destructive',
    });
  }
}
</script>

<template>
  <div class="space-y-4">
    <p v-if="!canEdit" class="text-xs text-muted-foreground">View only — secrets redacted. Admin or Operator required to edit.</p>

    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-sm text-muted-foreground">
        When a serious event fires, mute related alerts for the same program.
      </p>
      <a
        href="https://super.docs.sconts.com/docs/05-advanced-management/event-notifications/#storm-suppression"
        target="_blank"
        rel="noopener noreferrer"
        class="inline-flex items-center gap-1 text-xs font-medium text-primary hover:underline"
      >
        Docs <ExternalLink class="w-3 h-3" />
      </a>
    </div>

    <div v-if="loading" class="flex justify-center py-16">
      <span class="inline-block w-6 h-6 border-2 border-muted-foreground/20 border-t-foreground/50 rounded-full animate-spin"></span>
    </div>

    <template v-else>
      <!-- Empty state -->
      <div
        v-if="!inhibitionRules.length"
        class="rounded-2xl bg-card p-6 ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
      >
        <div class="text-center">
          <div class="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-2xl bg-muted text-muted-foreground/60">
            <Shield class="w-5 h-5" />
          </div>
          <p class="text-sm font-medium text-foreground/80">No inhibition rules yet</p>
          <p class="mt-1 text-xs text-muted-foreground">Follow three steps: When → Mute targets → Duration.</p>
        </div>
        <div v-if="canEdit" class="mx-auto mt-5 max-w-md space-y-3 rounded-xl border border-border bg-muted/30 px-4 py-4">
          <p class="text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">Suggested flow</p>
          <ol class="space-y-2 text-sm">
            <li class="flex items-start gap-2.5">
              <span class="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-primary/10 text-[11px] font-semibold text-primary">1</span>
              <span><span class="font-medium">When</span> Process Fatal fires</span>
            </li>
            <li class="flex items-start gap-2.5">
              <span class="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-destructive/10 text-[11px] font-semibold text-destructive">2</span>
              <span><span class="font-medium">Mute targets</span> Process Restarting (Backoff)</span>
            </li>
            <li class="flex items-start gap-2.5">
              <span class="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-muted text-[11px] font-semibold text-muted-foreground">3</span>
              <span><span class="font-medium">For</span> 5 min · same program</span>
            </li>
          </ol>
          <UiButton size="sm" class="gap-1.5" @click="openSuggested">
            <Plus class="w-3.5 h-3.5" /> Use this rule
          </UiButton>
        </div>
      </div>

      <!-- Table -->
      <div
        v-else
        class="overflow-hidden rounded-2xl bg-card ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
      >
        <div class="flex flex-wrap items-center justify-between gap-3 border-b border-border/40 px-5 py-3">
          <div class="relative min-w-[200px] max-w-[300px] flex-1">
            <Search class="w-3.5 h-3.5 absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground/60 pointer-events-none" />
            <input
              v-model="search"
              type="search"
              placeholder="Search rules..."
              aria-label="Search rules"
              class="field-control field-control-sm !pl-8 !text-xs"
            />
          </div>
          <span class="text-xs text-muted-foreground tabular-nums">
            {{ filteredRules.length }} of {{ inhibitionRules.length }} rule(s)
          </span>
        </div>

        <div class="data-table-scroll">
          <table class="data-table min-w-[780px]">
            <thead>
              <tr>
                <th>Rule</th>
                <th>When</th>
                <th class="w-9"></th>
                <th>Mute targets</th>
                <th>Duration</th>
                <th class="text-right">Actions</th>
              </tr>
            </thead>
            <tbody>
              <template v-if="filteredRules.length === 0">
                <tr class="!border-0">
                  <td colspan="6">
                    <div class="flex flex-col items-center px-5 py-12 text-center">
                      <p class="text-sm font-medium text-foreground/80">No matching rules</p>
                      <p class="mt-1 text-xs text-muted-foreground">Try a different search term.</p>
                    </div>
                  </td>
                </tr>
              </template>

              <template v-else>
              <tr v-for="{ rule, index } in pagedRules" :key="rule.id || index" class="hover:bg-muted/25">
                <td>
                  <div class="inline-flex items-center gap-2">
                    <span class="inline-flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-[7px] bg-muted text-[11px] font-semibold text-muted-foreground">
                      {{ index + 1 }}
                    </span>
                    <span class="cell-main">Rule {{ index + 1 }}</span>
                  </div>
                  <div class="cell-meta ml-[30px] mt-0.5">{{ scopeLabel(rule) }}</div>
                </td>
                <td>
                  <div class="flex flex-wrap items-center gap-1">
                    <span
                      v-for="src in rule.sources"
                      :key="'s-' + src"
                      class="inline-flex items-center rounded-md bg-primary/10 px-2 py-0.5 text-[11px] font-medium text-primary"
                      :title="eventLabel(src)"
                    >{{ shortEventLabel(src) }}</span>
                    <span v-if="!rule.sources.length" class="text-xs text-muted-foreground/40">…</span>
                  </div>
                </td>
                <td class="text-center">
                  <ArrowRight class="inline-block w-3.5 h-3.5 text-muted-foreground/40" />
                </td>
                <td>
                  <div class="flex flex-wrap items-center gap-1">
                    <span
                      v-for="tgt in rule.targets"
                      :key="'t-' + tgt"
                      class="inline-flex items-center rounded-md bg-destructive/10 px-2 py-0.5 text-[11px] font-medium text-destructive"
                      :title="eventLabel(tgt)"
                    >{{ shortEventLabel(tgt) }}</span>
                    <span v-if="!rule.targets.length" class="text-xs text-muted-foreground/40">…</span>
                  </div>
                </td>
                <td>
                  <div class="cell-main !font-medium">{{ formatMuteDuration(rule.ttl_secs) }}</div>
                  <div class="cell-meta mt-0.5 tabular-nums">{{ rule.ttl_secs }}s</div>
                </td>
                <td class="text-right">
                  <div v-if="canEdit" class="inline-flex items-center gap-0.5">
                    <button
                      type="button"
                      class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                      title="Edit"
                      @click="openEdit(rule, index)"
                    >
                      <Pencil class="w-3.5 h-3.5" />
                    </button>
                    <button
                      type="button"
                      class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive"
                      title="Delete"
                      @click="removeRule(rule, index)"
                    >
                      <Trash2 class="w-3.5 h-3.5" />
                    </button>
                  </div>
                  <span v-else class="text-muted-foreground/30">—</span>
                </td>
              </tr>
              </template>
            </tbody>
          </table>
        </div>
        <BasePagination
          v-model:page="rulePage"
          v-model:page-size="rulePageSize"
          :total="filteredRules.length"
          noun="rules"
        />
      </div>
    </template>

    <!-- Create / Edit rule modal -->
    <UiDialog
      v-model:open="modalOpen"
      size="xl"
      :title="modalMode === 'edit' ? 'Edit Inhibition Rule' : 'New Inhibition Rule'"
      description="When a matching event fires, mute related alerts for the same program during the window."
    >
      <div>
        <!-- Step 1 -->
        <div class="relative flex gap-3 pb-5">
          <div class="flex shrink-0 flex-col items-center">
            <span class="inline-flex h-6 w-6 items-center justify-center rounded-full bg-primary text-[11px] font-semibold text-primary-foreground">1</span>
            <span class="mt-1.5 w-px flex-1 bg-border" aria-hidden="true"></span>
          </div>
          <div class="min-w-0 flex-1">
            <div class="text-[13px] font-semibold">When this happens</div>
            <p class="mb-2.5 mt-0.5 text-xs text-muted-foreground">Events that start or refresh the mute window.</p>
            <div class="flex flex-wrap gap-1.5">
              <label
                v-for="ev in EVENT_OPTIONS"
                :key="'src-' + ev.value"
                class="inline-flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs transition-colors"
                :class="form.sources.includes(ev.value)
                  ? 'border-primary/45 bg-primary/5 text-foreground'
                  : 'border-border hover:bg-muted/40'"
              >
                <input
                  type="checkbox"
                  class="w-3.5 h-3.5 rounded accent-primary"
                  :checked="form.sources.includes(ev.value)"
                  @change="(e: Event) => toggleEvent('sources', ev.value, (e.target as HTMLInputElement).checked)"
                />
                {{ ev.label }}
              </label>
            </div>
          </div>
        </div>

        <!-- Step 2 -->
        <div class="relative flex gap-3 pb-5">
          <div class="flex shrink-0 flex-col items-center">
            <span class="inline-flex h-6 w-6 items-center justify-center rounded-full bg-destructive text-[11px] font-semibold text-white">2</span>
            <span class="mt-1.5 w-px flex-1 bg-border" aria-hidden="true"></span>
          </div>
          <div class="min-w-0 flex-1">
            <div class="text-[13px] font-semibold">Mute targets</div>
            <p class="mb-2.5 mt-0.5 text-xs text-muted-foreground">
              Events to silence for the same program while the window is active.
            </p>
            <div class="flex flex-wrap gap-1.5">
              <label
                v-for="ev in EVENT_OPTIONS"
                :key="'tgt-' + ev.value"
                class="inline-flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs transition-colors"
                :class="form.targets.includes(ev.value)
                  ? 'border-destructive/45 bg-destructive/5 text-foreground'
                  : 'border-border hover:bg-muted/40'"
              >
                <input
                  type="checkbox"
                  class="w-3.5 h-3.5 rounded accent-destructive"
                  :checked="form.targets.includes(ev.value)"
                  @change="(e: Event) => toggleEvent('targets', ev.value, (e.target as HTMLInputElement).checked)"
                />
                {{ ev.label }}
              </label>
            </div>
            <div v-if="ruleHasOverlap" class="mt-2 flex items-start gap-1.5 text-[11px] text-muted-foreground">
              <AlertTriangle class="w-3 h-3 shrink-0 mt-0.5 text-warning" />
              <span>Overlap: events selected on both sides still send once, then further repeats are muted for the duration.</span>
            </div>
          </div>
        </div>

        <!-- Step 3 -->
        <div class="relative flex gap-3">
          <div class="flex shrink-0 flex-col items-center">
            <span class="inline-flex h-6 w-6 items-center justify-center rounded-full bg-muted text-[11px] font-semibold text-muted-foreground ring-1 ring-border">3</span>
          </div>
          <div class="min-w-0 flex-1">
            <div class="text-[13px] font-semibold">Mute for how long</div>
            <p class="mb-2.5 mt-0.5 text-xs text-muted-foreground">Applies only to the same program name.</p>
            <div class="flex flex-wrap items-center gap-2">
              <div class="inline-flex gap-0.5 rounded-lg bg-muted/80 p-0.5">
                <button
                  v-for="preset in DURATION_PRESETS"
                  :key="preset"
                  type="button"
                  class="rounded-md px-2.5 py-1 text-[11.5px] font-medium transition-colors"
                  :class="form.ttl_secs === preset
                    ? 'bg-card text-foreground shadow-[0_1px_2px_hsl(220_20%_20%/0.08)]'
                    : 'text-muted-foreground hover:text-foreground'"
                  @click="setDuration(preset)"
                >
                  {{ formatMuteDuration(preset) }}
                </button>
              </div>
              <label class="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                <input
                  v-model.number="form.ttl_secs"
                  type="number"
                  min="30"
                  max="3600"
                  step="30"
                  class="field-control field-control-sm !w-[78px] !text-center !text-xs font-mono tabular-nums"
                />
                seconds
              </label>
            </div>
            <div class="mt-2.5 inline-flex items-center gap-1.5 text-[11.5px] text-muted-foreground">
              <Lock class="w-3.5 h-3.5 text-muted-foreground/60" />
              Scope: same program (<span class="font-mono">program_name</span>)
            </div>
          </div>
        </div>
      </div>

      <template #footer>
        <div class="flex items-center justify-end gap-2">
          <UiButton variant="ghost" size="sm" @click="modalOpen = false">Cancel</UiButton>
          <UiButton size="sm" class="gap-1.5" :disabled="saving" @click="saveRule">
            <span v-if="saving" class="inline-block w-3 h-3 border-2 border-primary-foreground/30 border-t-primary-foreground rounded-full animate-spin"></span>
            {{ saving ? 'Saving…' : 'Save Rule' }}
          </UiButton>
        </div>
      </template>
    </UiDialog>
  </div>
</template>
