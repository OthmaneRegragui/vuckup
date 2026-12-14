/* vuckup UI: small, dependency-free page controller.
 *
 * Every page shares this file. `document.body.dataset.page` selects the
 * initializer; shared widgets (sidebar, toasts) come from server-side slots.
 */

const S = {
  token: localStorage.getItem('vuckup.token') || '',
  session: null,
  sources: [],
  stats: null,
  config: null,
  settings: null,
  editing: null,
  versionsSource: null,
  targets: [],
  targetEditing: null,
};

const $ = (id) => document.getElementById(id);

// Client-side filters for the sources list; mirrored in the URL so a refresh
// or a trip into a source keeps the current view.
const SOURCE_FILTERS = { q: '', engine: '', schedule: '', uploads: '' };

document.addEventListener('DOMContentLoaded', () => {
  wireCommon();
  wirePage();
  start();
});

async function start() {
  try {
    S.session = await api('/auth/session');
    const page = document.body.dataset.page;
    if (page === 'login') {
      initLogin();
      return;
    }
    if (S.session.auth_required && !S.session.authenticated) {
      location.replace(`/login?next=${encodeURIComponent(location.pathname + location.search)}`);
      return;
    }
    paintSession();
    await refreshCommon();
    await initPage();
  } catch (err) {
    if (err.status === 401) {
      location.replace('/login');
      return;
    }
    toast(err.message, 'error');
  }
}

function wireCommon() {
  $('backup-all')?.addEventListener('click', backupAll);
  $('logout')?.addEventListener('click', logout);
}

function wirePage() {
  const page = document.body.dataset.page;
  if (page === 'login') {
    $('login-form')?.addEventListener('submit', submitLogin);
    $('login-alt')?.addEventListener('click', toggleLoginMode);
  } else if (page === 'source') {
    $('source-form')?.addEventListener('submit', submitSource);
    $('f-engine')?.addEventListener('change', updateEngineFields);
    $('f-keystone-target')?.addEventListener('change', loadBuckets);
    $('f-schedule-enabled')?.addEventListener('change', updateScheduleFields);
    $('f-schedule-frequency')?.addEventListener('change', updateScheduleFields);
  } else if (page === 'sources') {
    wireSourceFilters();
  } else if (page === 'settings') {
    $('target-add')?.addEventListener('click', () => openTargetEditor(null));
    $('target-add-empty')?.addEventListener('click', () => openTargetEditor(null));
    $('target-cancel')?.addEventListener('click', closeTargetEditor);
    $('target-form')?.addEventListener('submit', submitTarget);
    $('target-test')?.addEventListener('click', testTargetForm);
  } else if (page === 'versions') {
    $('versions-backup')?.addEventListener('click', backupCurrentSource);
    $('versions-test')?.addEventListener('click', testCurrentSource);
    $('versions-test-keystone')?.addEventListener('click', testCurrentKeystone);
    $('versions-prune')?.addEventListener('click', pruneCurrentSource);
    $('manifest-close')?.addEventListener('click', () => {
      $('manifest-panel').hidden = true;
    });
  }
}

async function initPage() {
  const page = document.body.dataset.page;
  if (page === 'overview') {
    renderStats();
    renderRecent();
  } else if (page === 'sources') {
    renderSources();
  } else if (page === 'source') {
    await loadSourceForm();
  } else if (page === 'versions') {
    await loadVersionsPage();
  } else if (page === 'settings') {
    renderSettings();
  }
}

// ── API & auth ───────────────────────────────────────────────────────────

async function api(path, { method = 'GET', body } = {}) {
  const headers = {};
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  if (S.token) headers['Authorization'] = `Bearer ${S.token}`;
  const res = await fetch(`/api${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = text;
    }
  }
  if (!res.ok) {
    const err = new Error(
      cleanError(
        (data && (data.detail || data.title)) || (typeof data === 'string' ? data : res.statusText)
      )
    );
    err.status = res.status;
    throw err;
  }
  return data;
}

const ERROR_PREFIX = /^(unauthorized|bad request|not found|conflict|engine error|secret store error|keystone error|internal error): /i;

function cleanError(message) {
  return typeof message === 'string' ? message.replace(ERROR_PREFIX, '') : message;
}

function paintSession() {
  const logout = $('logout');
  if (logout) logout.hidden = !S.session?.auth_required;
  const note = $('sidebar-note');
  if (note && S.config) {
    note.textContent = S.config.secret_backend
      ? `Secrets: ${S.config.secret_backend}`
      : 'Local instance';
  }
  const version = $('app-version');
  if (version && S.config?.version) {
    version.textContent = `v${S.config.version}`;
    version.title = `vuckup v${S.config.version} on GitHub`;
  }
}

async function logout() {
  try {
    await api('/auth/logout', { method: 'POST' });
  } catch {
    /* best effort */
  }
  S.token = '';
  localStorage.removeItem('vuckup.token');
  location.assign('/login');
}

// ── Shared data ──────────────────────────────────────────────────────────

async function refreshCommon() {
  const [config, stats, sources, settings] = await Promise.all([
    api('/config'),
    api('/stats'),
    api('/sources'),
    api('/settings'),
  ]);
  S.config = config;
  S.stats = stats;
  S.sources = sources;
  S.settings = settings;
  S.targets = settings.keystone_targets || [];
  paintSession();
}

async function refreshCurrentPage() {
  await refreshCommon();
  const page = document.body.dataset.page;
  if (page === 'overview') {
    renderStats();
    renderRecent();
  } else if (page === 'sources') {
    renderSources();
  } else if (page === 'versions') {
    await loadVersions();
  } else if (page === 'settings') {
    renderSettings();
  }
}

// ── Overview ─────────────────────────────────────────────────────────────

function renderStats() {
  if (!$('stat-sources')) return;
  const stats = S.stats || { sources: 0, versions: 0, total_bytes: 0 };
  $('stat-sources').textContent = stats.sources;
  $('stat-versions').textContent = stats.versions;
  $('stat-bytes').textContent = bytes(stats.total_bytes);
  $('stat-targets').textContent = S.targets.length;
}

function renderRecent() {
  const root = $('recent');
  if (!root) return;
  root.replaceChildren();
  const versions = S.stats?.recent_versions || [];
  if (!versions.length) {
    const row = el('tr');
    const cell = el('td', 'muted', 'No backups yet. Register a source to get started.');
    cell.colSpan = 5;
    row.appendChild(cell);
    root.appendChild(row);
    return;
  }
  for (const version of versions) {
    const row = el('tr');
    row.appendChild(el('td', 'cell-title', version.source_name));
    row.appendChild(statusCell(version.status));
    row.appendChild(el('td', 'mono', bytes(version.size_bytes)));
    row.appendChild(el('td', 'muted', version.label || '—'));
    row.appendChild(el('td', 'muted', fmtDate(version.created_at)));
    root.appendChild(row);
  }
}

// ── Sources list ─────────────────────────────────────────────────────────

function renderSources() {
  const root = $('sources-body');
  if (!root) return;
  root.replaceChildren();

  const all = S.sources;
  const shown = all.filter(sourceMatchesFilters);
  const filtering = sourceFiltersActive();

  $('sources-toolbar').hidden = all.length === 0;
  $('sources-clear').hidden = !filtering;
  $('empty').hidden = all.length > 0;
  $('sources-table-wrap').hidden = shown.length === 0;
  $('sources-none').hidden = !(all.length > 0 && shown.length === 0);
  $('source-count').textContent = !all.length
    ? 'No sources configured'
    : filtering
      ? `${shown.length} of ${all.length} shown`
      : `${all.length} configured`;

  for (const source of shown) {
    const id = encodeURIComponent(source.id);
    const row = el('tr');

    const nameCell = el('td', 'col-source');
    nameCell.dataset.label = 'Source';
    const name = linkButton(source.name, 'cell-title', `/sources/${id}/versions`);
    nameCell.appendChild(name);
    nameCell.appendChild(el('span', 'badge plain engine-badge', engineLabel(source.engine)));
    nameCell.appendChild(el('div', 'cell-sub', source.endpoint));
    row.appendChild(nameCell);

    const folderCell = el('td', `col-folder ${source.backup_dir ? 'mono' : 'muted'}`, source.backup_dir || 'default');
    folderCell.dataset.label = 'Backup folder';
    row.appendChild(folderCell);

    row.appendChild(scheduleCell(source));
    row.appendChild(keystoneCell(source));

    const versionsCell = el('td', 'col-versions mono', String(source.version_count));
    versionsCell.dataset.label = 'Versions';
    row.appendChild(versionsCell);

    const lastCell = el(
      'td',
      `col-last ${source.last_backup_at ? '' : 'muted'}`.trim(),
      source.last_backup_at ? fmtShortDate(source.last_backup_at) : 'never'
    );
    lastCell.dataset.label = 'Last backup';
    if (source.last_backup_at) lastCell.title = fmtDate(source.last_backup_at);
    row.appendChild(lastCell);

    const actions = el('td', 'actions-col col-actions');
    actions.dataset.label = 'Actions';
    const wrap = el('div', 'row-actions');
    wrap.appendChild(button('Backup', 'btn sm primary', () => backupSource(source)));
    wrap.appendChild(linkButton('Versions', 'btn ghost sm', `/sources/${id}/versions`));
    wrap.appendChild(linkButton('Edit', 'btn ghost sm', `/sources/${id}/edit`));
    wrap.appendChild(button('Test', 'btn ghost sm', () => testSource(source)));
    wrap.appendChild(button('Delete', 'btn ghost sm danger', () => deleteSource(source)));
    actions.appendChild(wrap);
    row.appendChild(actions);
    root.appendChild(row);
  }
}

function wireSourceFilters() {
  const search = $('sources-search');
  if (!search) return;

  const params = new URLSearchParams(location.search);
  search.value = params.get('q') || '';
  $('sources-engine').value = params.get('engine') || '';
  $('sources-schedule').value = params.get('schedule') || '';
  $('sources-uploads').value = params.get('uploads') || '';
  // Read back from the controls so unknown query values fall back to "all".
  SOURCE_FILTERS.q = search.value;
  SOURCE_FILTERS.engine = $('sources-engine').value;
  SOURCE_FILTERS.schedule = $('sources-schedule').value;
  SOURCE_FILTERS.uploads = $('sources-uploads').value;

  search.addEventListener('input', () => {
    SOURCE_FILTERS.q = search.value;
    updateSourceFilters();
  });
  $('sources-engine').addEventListener('change', () => {
    SOURCE_FILTERS.engine = $('sources-engine').value;
    updateSourceFilters();
  });
  $('sources-schedule').addEventListener('change', () => {
    SOURCE_FILTERS.schedule = $('sources-schedule').value;
    updateSourceFilters();
  });
  $('sources-uploads').addEventListener('change', () => {
    SOURCE_FILTERS.uploads = $('sources-uploads').value;
    updateSourceFilters();
  });
  $('sources-clear').addEventListener('click', clearSourceFilters);
  $('sources-none-clear').addEventListener('click', clearSourceFilters);
}

function updateSourceFilters() {
  syncSourceFilterUrl();
  renderSources();
}

function clearSourceFilters() {
  SOURCE_FILTERS.q = '';
  SOURCE_FILTERS.engine = '';
  SOURCE_FILTERS.schedule = '';
  SOURCE_FILTERS.uploads = '';
  $('sources-search').value = '';
  $('sources-engine').value = '';
  $('sources-schedule').value = '';
  $('sources-uploads').value = '';
  updateSourceFilters();
}

function syncSourceFilterUrl() {
  const params = new URLSearchParams();
  if (SOURCE_FILTERS.q.trim()) params.set('q', SOURCE_FILTERS.q.trim());
  if (SOURCE_FILTERS.engine) params.set('engine', SOURCE_FILTERS.engine);
  if (SOURCE_FILTERS.schedule) params.set('schedule', SOURCE_FILTERS.schedule);
  if (SOURCE_FILTERS.uploads) params.set('uploads', SOURCE_FILTERS.uploads);
  const query = params.toString();
  history.replaceState(null, '', query ? `${location.pathname}?${query}` : location.pathname);
}

function sourceFiltersActive() {
  return Boolean(
    SOURCE_FILTERS.q.trim() ||
      SOURCE_FILTERS.engine ||
      SOURCE_FILTERS.schedule ||
      SOURCE_FILTERS.uploads
  );
}

function sourceMatchesFilters(source) {
  if (SOURCE_FILTERS.engine && source.engine !== SOURCE_FILTERS.engine) return false;
  if (SOURCE_FILTERS.schedule) {
    const scheduled = Boolean(source.schedule);
    if (scheduled !== (SOURCE_FILTERS.schedule === 'scheduled')) return false;
  }
  if (SOURCE_FILTERS.uploads) {
    const ready = sourceUploadsEnabled(source);
    if (ready !== (SOURCE_FILTERS.uploads === 'yes')) return false;
  }

  const needles = SOURCE_FILTERS.q.trim().toLowerCase();
  if (!needles) return true;
  return [
    source.name,
    source.endpoint,
    source.host,
    source.database,
    source.username,
    source.backup_dir,
    source.keystone_bucket,
    scheduleLabel(source.schedule),
    sourceKeystoneName(source),
  ]
    .filter(Boolean)
    .join(' ')
    .toLowerCase()
    .includes(needles);
}

// Whether the source would actually attempt an upload: it needs a bucket and
// either an inline server, a saved server, or the deployment default.
function sourceUploadsEnabled(source) {
  if (!source.keystone_bucket) return false;
  return Boolean(
    source.keystone ||
      source.keystone_target_id ||
      S.targets.some((target) => target.is_default)
  );
}

function sourceKeystoneName(source) {
  if (source.keystone) return 'inline server';
  const target = source.keystone_target_id
    ? S.targets.find((candidate) => candidate.id === source.keystone_target_id)
    : S.targets.find((candidate) => candidate.is_default);
  return target?.name || '';
}

function scheduleCell(source) {
  const cell = el('td', 'col-schedule');
  cell.dataset.label = 'Schedule';
  if (!source.schedule) {
    cell.appendChild(el('span', 'muted', 'manual'));
    return cell;
  }
  cell.appendChild(el('div', 'mono', scheduleLabel(source.schedule)));
  if (source.next_backup_at) {
    const next = el('div', 'cell-sub', `next ${fmtShortDate(source.next_backup_at)}`);
    next.title = `Next run: ${fmtDate(source.next_backup_at)}`;
    cell.appendChild(next);
  }
  return cell;
}

function keystoneCell(source) {
  const cell = el('td', 'col-keystone');
  cell.dataset.label = 'Keystone';
  const saved = source.keystone_target_id
    ? S.targets.find((target) => target.id === source.keystone_target_id)
    : S.targets.find((target) => target.is_default);
  if (source.keystone) {
    cell.appendChild(el('span', 'badge accent', 'inline'));
  } else if (source.keystone_target_id) {
    cell.appendChild(el('span', 'badge', saved ? saved.name : 'saved server'));
  } else if (saved) {
    cell.appendChild(el('span', 'badge plain', 'default'));
    cell.appendChild(el('div', 'cell-sub', saved.name));
  } else {
    cell.appendChild(el('span', 'muted', 'not configured'));
    return cell;
  }
  cell.appendChild(
    el('div', source.keystone_bucket ? 'cell-sub' : 'cell-sub muted', source.keystone_bucket || 'no bucket')
  );
  return cell;
}

async function deleteSource(source) {
  if (!confirm(`Delete source '${source.name}' and its local versions?`)) return;
  try {
    await api(`/sources/${encodeURIComponent(source.id)}`, { method: 'DELETE' });
    toast(`Source '${source.name}' deleted`);
    await refreshCurrentPage();
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function testSource(source) {
  toast(`Testing ${source.name}…`);
  try {
    const res = await api(`/sources/${encodeURIComponent(source.id)}/test`, { method: 'POST' });
    toast(res.message, res.ok ? 'ok' : 'error');
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function backupSource(source) {
  toast(`Backing up ${source.name}…`);
  try {
    const res = await api(`/sources/${encodeURIComponent(source.id)}/backup`, {
      method: 'POST',
      body: {},
    });
    toast(`Backup ${res.version.status}: ${bytes(res.version.size_bytes)}`, 'ok');
    if (res.warning) toast(res.warning, 'warn');
    await refreshCurrentPage();
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function backupAll() {
  if (!S.sources.length) return toast('No sources configured', 'warn');
  toast('Backing up all sources…');
  try {
    const results = await api('/backup-all', { method: 'POST', body: {} });
    const ok = results.filter((r) => r.version.status === 'completed').length;
    const failed = results.length - ok;
    toast(`Backup-all finished: ${ok} completed, ${failed} failed`, failed ? 'warn' : 'ok');
    for (const result of results) {
      if (result.warning) toast(`${result.version.source_name}: ${result.warning}`, 'warn');
    }
    await refreshCurrentPage();
  } catch (err) {
    toast(err.message, 'error');
  }
}

// ── Source editor page ───────────────────────────────────────────────────

function editSourceId() {
  const match = location.pathname.match(/^\/sources\/([^/]+)\/edit\/?$/);
  return match ? decodeURIComponent(match[1]) : null;
}

async function loadSourceForm() {
  const id = editSourceId();
  if (id) {
    try {
      S.editing = await api(`/sources/${encodeURIComponent(id)}`);
    } catch (err) {
      showFormError(err.message);
      return;
    }
  } else {
    S.editing = null;
  }
  await populateSourceForm(S.editing);
}

async function populateSourceForm(source) {
  $('source-page-title').textContent = source ? `Edit ${source.name}` : 'Add source';
  $('source-submit').textContent = source ? 'Save changes' : 'Save source';
  document.title = source ? `Edit ${source.name} · vuckup` : 'Add source · vuckup';
  $('form-error').hidden = true;

  $('f-name').value = source?.name || '';
  $('f-engine').value = source?.engine || 'postgres';
  $('f-host').value = source?.host || '';
  $('f-port').value = source?.port || '';
  $('f-database').value = source?.database || '';
  $('f-username').value = source?.username || '';
  $('f-password').value = '';
  $('f-password').placeholder = source ? 'leave blank to keep' : 'stored in the secret store';
  $('f-sslmode').value = source?.options?.sslmode || '';
  $('f-mysql-tls').value = source?.options?.mysql_tls || '';
  $('f-globals').checked = !!source?.options?.include_globals;
  $('f-backup-dir').value = source?.backup_dir || '';
  populateSchedule(source?.schedule, source?.next_backup_at);

  const legacy = $('legacy-keystone');
  legacy.hidden = !source?.keystone;
  $('f-k-clear').checked = false;

  const select = $('f-keystone-target');
  select.replaceChildren();
  select.appendChild(new Option('Deployment default', ''));
  for (const target of S.targets) {
    const label = target.is_default ? `${target.name} (default)` : target.name;
    select.appendChild(new Option(label, target.id));
  }
  select.value = source?.keystone_target_id || '';

  updateEngineFields();
  await loadBuckets();
}

// Fill the bucket picker from the server's bot key. The bucket belongs to the
// source, so this is the only place it is chosen.
async function loadBuckets() {
  const select = $('f-keystone-bucket');
  const label = select?.closest('label');
  const hint = $('keystone-bucket-hint');
  const none = $('keystone-none');
  if (!select || !label || !hint) return;

  const stored = S.editing?.keystone_bucket || select.value || '';
  const targetId = $('f-keystone-target').value.trim();
  const hasServer = S.targets.length > 0 || !!S.editing?.keystone;
  label.hidden = !hasServer;
  hint.hidden = !hasServer;
  none.hidden = hasServer;
  if (!hasServer) {
    select.replaceChildren();
    return;
  }

  select.replaceChildren(new Option('Loading…', ''));
  select.disabled = true;
  const params = new URLSearchParams();
  if (targetId) params.set('target_id', targetId);
  else if (S.editing?.id) params.set('source_id', S.editing.id);
  try {
    const buckets = await api(`/keystone/buckets?${params.toString()}`);
    const writable = buckets.filter((bucket) => bucket.can_upload);
    select.replaceChildren(new Option('Select a bucket…', ''));
    for (const bucket of writable) select.appendChild(new Option(bucket.name, bucket.name));
    if (stored && !writable.some((bucket) => bucket.name === stored)) {
      select.appendChild(new Option(`${stored} (not writable)`, stored));
    }
    select.value = stored;
    hint.textContent = writable.length
      ? 'Versions land in <bucket>/<backup folder>/<version>.'
      : 'This bot key cannot upload to any bucket on the selected server.';
    select.disabled = false;
  } catch (err) {
    select.replaceChildren();
    if (stored) select.appendChild(new Option(stored, stored));
    select.value = stored;
    select.disabled = false;
    hint.textContent = err.message;
  }
}

function updateEngineFields() {
  if (!$('f-engine')) return;
  const engine = $('f-engine').value;
  const sqlite = engine === 'sqlite';
  $('network-fields').hidden = sqlite;
  $('auth-fields').hidden = sqlite;
  $('pg-fields').hidden = engine !== 'postgres';
  $('mysql-fields').hidden = engine !== 'mysql';
  $('mysql-tls-hint').hidden = engine !== 'mysql';
  $('f-database').placeholder = sqlite ? '/var/lib/app/data.db' : 'appdb';
  $('f-database').labels[0].firstChild.textContent = sqlite ? 'File path ' : 'Database ';
}

// ── Automatic backups ────────────────────────────────────────────────────

const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

function browserTimezone() {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  } catch {
    return 'UTC';
  }
}

function populateSchedule(schedule, nextBackupAt) {
  const day = $('f-schedule-day');
  if (!day) return;
  if (!day.options.length) {
    for (let value = 1; value <= 31; value += 1) {
      day.appendChild(new Option(String(value), String(value)));
    }
  }

  const zones = $('f-schedule-tz');
  let names = [];
  try {
    names = Intl.supportedValuesOf ? Intl.supportedValuesOf('timeZone') : [];
  } catch {
    names = [];
  }
  if (!names.includes('UTC')) names.push('UTC');
  const selectedZone = schedule?.timezone || browserTimezone();
  if (!names.includes(selectedZone)) names.unshift(selectedZone);
  zones.replaceChildren();
  for (const name of names) zones.appendChild(new Option(name, name));

  $('f-schedule-enabled').checked = !!schedule;
  $('f-schedule-frequency').value = schedule?.frequency || 'daily';
  $('f-schedule-weekday').value = String(schedule?.weekday || 1);
  day.value = String(schedule?.day || 1);
  $('f-schedule-time').value = schedule?.time || '03:00';
  zones.value = selectedZone;

  $('schedule-next').textContent = nextBackupAt ? fmtDate(nextBackupAt) : 'computed when you save';
  updateScheduleFields();
}

function updateScheduleFields() {
  const enabled = $('f-schedule-enabled');
  if (!enabled) return;
  const on = enabled.checked;
  $('schedule-fields').hidden = !on;
  const frequency = $('f-schedule-frequency').value;
  $('schedule-weekday-label').hidden = frequency !== 'weekly';
  $('schedule-day-label').hidden = frequency !== 'monthly';
}

function collectSchedule() {
  if (!$('f-schedule-enabled').checked) return null;
  const time = $('f-schedule-time').value.trim();
  if (!time) {
    showFormError('Pick a time for the automatic backup, or turn scheduling off.');
    return undefined;
  }
  const frequency = $('f-schedule-frequency').value;
  const schedule = {
    frequency,
    time,
    timezone: $('f-schedule-tz').value || 'UTC',
  };
  if (frequency === 'weekly') schedule.weekday = Number($('f-schedule-weekday').value);
  if (frequency === 'monthly') schedule.day = Number($('f-schedule-day').value);
  return schedule;
}

function scheduleLabel(schedule) {
  if (!schedule) return 'manual';
  const time = schedule.time || '';
  if (schedule.frequency === 'weekly') {
    return `weekly ${WEEKDAYS[(schedule.weekday || 1) - 1]} ${time}`;
  }
  if (schedule.frequency === 'monthly') {
    return `monthly day ${schedule.day || 1} ${time}`;
  }
  return `daily ${time}`;
}

function showFormError(message) {
  const error = $('form-error');
  error.textContent = message;
  error.hidden = false;
}

async function submitSource(event) {
  event.preventDefault();
  $('form-error').hidden = true;
  const engine = $('f-engine').value;
  const sqlite = engine === 'sqlite';
  const portText = $('f-port').value.trim();
  const selectedTarget = $('f-keystone-target').value.trim();
  const payload = {
    name: $('f-name').value.trim(),
    engine,
    host: sqlite ? null : blankOrNull($('f-host').value),
    port: sqlite || !portText ? null : Number(portText),
    database: $('f-database').value.trim(),
    username: sqlite ? null : blankOrNull($('f-username').value),
    password: blankOrNull($('f-password').value),
    options: {
      sslmode: engine === 'postgres' ? blankOrNull($('f-sslmode').value) : null,
      mysql_tls: engine === 'mysql' ? blankOrNull($('f-mysql-tls').value) : null,
      include_globals: engine === 'postgres' ? $('f-globals').checked : false,
      sqlite_snapshot: false,
      extra_args: [],
      timeout_secs: null,
    },
    backup_dir: blankOrNull($('f-backup-dir').value),
    keystone_bucket: blankOrNull($('f-keystone-bucket').value),
  };

  const schedule = collectSchedule();
  if (schedule === undefined) return;
  payload.schedule = schedule;

  const hasServer = S.targets.length > 0 || !!S.editing?.keystone;
  if (hasServer && !payload.keystone_bucket) {
    showFormError('Choose a Keystone bucket, or remove the upload server from this source.');
    return;
  }

  if (selectedTarget) {
    payload.keystone_target_id = selectedTarget;
    // A saved server replaces any legacy inline target on this source.
    if (S.editing?.keystone) payload.clear_keystone = true;
  } else if (S.editing?.keystone_target_id) {
    payload.clear_keystone_target = true;
  }
  if (S.editing && $('f-k-clear').checked) {
    payload.clear_keystone = true;
  }

  try {
    if (S.editing) {
      await api(`/sources/${encodeURIComponent(S.editing.id)}`, { method: 'PUT', body: payload });
      toast(`Source '${payload.name}' updated`);
    } else {
      await api('/sources', { method: 'POST', body: payload });
      toast(`Source '${payload.name}' added`);
    }
    location.assign('/sources');
  } catch (err) {
    showFormError(err.message);
  }
}

// ── Settings: Keystone servers ───────────────────────────────────────────

function renderSettings() {
  const loginEnabled = !!S.settings?.login_enabled;
  const tokenEnabled = !!S.settings?.token_enabled;
  $('auth-login').textContent = loginEnabled ? 'Enabled' : 'Disabled';
  $('auth-token').textContent = tokenEnabled ? 'Enabled' : 'Disabled';
  $('auth-login-hint').textContent = loginEnabled
    ? 'Browsers sign in at /login. Change VUCKUP_ADMIN_PASSWORD and restart to update it.'
    : 'Set VUCKUP_ADMIN_PASSWORD in the environment to enable the login page.';
  $('auth-token-hint').textContent = tokenEnabled
    ? 'Bearer tokens are accepted for /api/*. Change VUCKUP_API_TOKEN and restart to update it.'
    : 'Set VUCKUP_API_TOKEN for CLI and API clients using Authorization: Bearer.';
  renderTargets();
}

function renderTargets() {
  const root = $('targets-body');
  if (!root) return;
  root.replaceChildren();
  $('targets-empty').hidden = S.targets.length > 0;
  $('target-count').textContent = S.targets.length
    ? `${S.targets.length} server${S.targets.length === 1 ? '' : 's'}`
    : 'None configured';

  for (const target of S.targets) {
    const row = el('tr');

    const nameCell = el('td');
    const nameLine = el('div', 'cell-title', target.name);
    if (target.is_default) nameLine.appendChild(el('span', 'badge accent', 'default'));
    nameCell.appendChild(nameLine);
    row.appendChild(nameCell);

    row.appendChild(el('td', 'mono', target.base_url));

    const keyCell = el('td');
    keyCell.appendChild(
      el(
        'span',
        target.has_bot_key ? 'badge ok' : 'badge warn',
        target.has_bot_key ? 'saved' : 'missing'
      )
    );
    row.appendChild(keyCell);

    const actions = el('td', 'actions-col');
    const wrap = el('div', 'row-actions');
    wrap.appendChild(button('Test', 'btn ghost sm', () => testSavedTarget(target)));
    wrap.appendChild(button('Edit', 'btn ghost sm', () => openTargetEditor(target)));
    if (!target.is_default) {
      wrap.appendChild(button('Set default', 'btn ghost sm', () => makeDefaultTarget(target)));
    }
    wrap.appendChild(button('Delete', 'btn ghost sm danger', () => deleteTarget(target)));
    actions.appendChild(wrap);
    row.appendChild(actions);
    root.appendChild(row);
  }
}

function openTargetEditor(target) {
  S.targetEditing = target;
  $('target-editor').hidden = false;
  $('target-editor-title').textContent = target ? `Edit ${target.name}` : 'Add Keystone server';
  $('target-error').hidden = true;
  $('t-name').value = target?.name || '';
  $('t-base-url').value = target?.base_url || '';
  $('t-manifest').checked = target ? target.upload_manifest : true;
  $('t-default').checked = target ? !!target.is_default : S.targets.length === 0;
  $('t-bot-key').value = '';
  $('t-bot-key').placeholder = target?.has_bot_key ? 'leave blank to keep' : 'bot API key';
  $('target-editor').scrollIntoView({ behavior: 'smooth', block: 'start' });
  $('t-name').focus();
}

function closeTargetEditor() {
  S.targetEditing = null;
  $('target-editor').hidden = true;
}

function targetPayload() {
  const payload = {
    name: $('t-name').value.trim(),
    base_url: $('t-base-url').value.trim(),
    upload_manifest: $('t-manifest').checked,
    is_default: $('t-default').checked,
  };
  const key = blankOrNull($('t-bot-key').value);
  if (key) payload.bot_key = key;
  return payload;
}

async function submitTarget(event) {
  event.preventDefault();
  const error = $('target-error');
  error.hidden = true;
  const payload = targetPayload();
  if (!payload.name || !payload.base_url) {
    error.textContent = 'Name and base URL are required.';
    error.hidden = false;
    return;
  }
  try {
    if (S.targetEditing) {
      await api(`/keystone-targets/${encodeURIComponent(S.targetEditing.id)}`, {
        method: 'PUT',
        body: payload,
      });
      toast(`Server '${payload.name}' updated`);
    } else {
      await api('/keystone-targets', { method: 'POST', body: payload });
      toast(`Server '${payload.name}' added`);
    }
    closeTargetEditor();
    await refreshCurrentPage();
  } catch (err) {
    error.textContent = err.message;
    error.hidden = false;
  }
}

async function testTargetForm() {
  const payload = targetPayload();
  if (!payload.base_url) {
    toast('Enter a base URL first.', 'error');
    return;
  }
  try {
    const res = await api('/keystone-targets/test', {
      method: 'POST',
      body: {
        target_id: S.targetEditing?.id || null,
        base_url: payload.base_url,
        bot_key: payload.bot_key || null,
      },
    });
    toast(res.message, res.ok ? 'ok' : 'error');
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function testSavedTarget(target) {
  toast(`Testing ${target.name}…`);
  try {
    const res = await api(`/keystone-targets/${encodeURIComponent(target.id)}/test`, {
      method: 'POST',
    });
    toast(res.message, res.ok ? 'ok' : 'error');
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function makeDefaultTarget(target) {
  try {
    await api(`/keystone-targets/${encodeURIComponent(target.id)}/default`, { method: 'POST' });
    toast(`'${target.name}' is now the default`);
    await refreshCurrentPage();
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function deleteTarget(target) {
  if (!confirm(`Delete Keystone server '${target.name}'? Sources using it fall back to the default.`)) {
    return;
  }
  try {
    await api(`/keystone-targets/${encodeURIComponent(target.id)}`, { method: 'DELETE' });
    toast(`Server '${target.name}' deleted`);
    await refreshCurrentPage();
  } catch (err) {
    toast(err.message, 'error');
  }
}

// ── Versions page ────────────────────────────────────────────────────────

function versionsSourceId() {
  const match = location.pathname.match(/^\/sources\/([^/]+)\/versions\/?$/);
  return match ? decodeURIComponent(match[1]) : null;
}

async function loadVersionsPage() {
  const id = versionsSourceId();
  if (!id) {
    $('versions-body').replaceChildren(errorRow(6, 'No source specified.'));
    return;
  }
  try {
    S.versionsSource = await api(`/sources/${encodeURIComponent(id)}`);
    $('versions-subtitle').textContent = `${S.versionsSource.name} · ${S.versionsSource.endpoint}`;
    document.title = `Versions · ${S.versionsSource.name} · vuckup`;
    await loadVersions();
  } catch (err) {
    $('versions-subtitle').textContent = '';
    $('versions-body').replaceChildren(errorRow(6, err.message));
  }
}

async function loadVersions() {
  if (!S.versionsSource) return;
  try {
    const versions = await api(
      `/sources/${encodeURIComponent(S.versionsSource.id)}/versions?limit=50`
    );
    renderVersions(versions);
  } catch (err) {
    $('versions-body').replaceChildren(errorRow(6, err.message));
  }
}

function renderVersions(versions) {
  const root = $('versions-body');
  root.replaceChildren();
  if (!versions.length) {
    const row = el('tr');
    const cell = el('td', 'muted', 'No versions yet. Run a backup to create one.');
    cell.colSpan = 6;
    row.appendChild(cell);
    root.appendChild(row);
    return;
  }
  for (const version of versions) {
    const row = el('tr');
    row.appendChild(el('td', 'muted', fmtDate(version.created_at)));
    const idCell = el('td', 'mono', version.id.slice(0, 12));
    idCell.title = version.id;
    row.appendChild(idCell);
    row.appendChild(statusCell(version.status));
    row.appendChild(el('td', 'mono', bytes(version.size_bytes)));
    row.appendChild(remoteCell(version));
    const actions = el('td', 'actions-col');
    const wrap = el('div', 'row-actions');
    wrap.appendChild(button('Details', 'btn sm', () => showVersionDetails(version)));
    wrap.appendChild(button('Upload', 'btn sm', () => uploadVersion(version)));
    wrap.appendChild(button('Delete', 'btn sm danger', () => deleteVersion(version)));
    actions.appendChild(wrap);
    row.appendChild(actions);
    root.appendChild(row);
  }
}

function remoteCell(version) {
  const cell = el('td');
  if (!version.remote) {
    cell.appendChild(el('span', 'muted', 'local only'));
    return cell;
  }
  const ok = version.remote.status === 'uploaded';
  cell.appendChild(el('span', `badge ${ok ? 'ok' : 'bad'}`, version.remote.status));
  return cell;
}

async function showVersionDetails(version) {
  try {
    const detail = await api(`/versions/${encodeURIComponent(version.id)}`);
    $('manifest-json').textContent = JSON.stringify(detail.manifest || detail, null, 2);
    const actions = $('manifest-actions');
    actions.replaceChildren();
    for (const artifact of detail.manifest?.artifacts || []) {
      actions.appendChild(
        button(`Download ${artifact.name}`, 'btn sm', () =>
          downloadArtifact(version.id, artifact.name)
        )
      );
    }
    $('manifest-panel').hidden = false;
    $('manifest-panel').scrollIntoView({ behavior: 'smooth', block: 'start' });
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function downloadArtifact(versionId, name) {
  try {
    const headers = S.token ? { Authorization: `Bearer ${S.token}` } : {};
    const res = await fetch(
      `/api/versions/${encodeURIComponent(versionId)}/artifacts/${encodeURIComponent(name)}`,
      { headers }
    );
    if (!res.ok) throw new Error(`download failed (${res.status})`);
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = name;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function uploadVersion(version) {
  toast(`Uploading ${version.id.slice(0, 8)} to Keystone…`);
  try {
    const updated = await api(`/versions/${encodeURIComponent(version.id)}/upload`, {
      method: 'POST',
    });
    toast(`Uploaded ${updated.remote?.files?.length || 0} file(s)`, 'ok');
  } catch (err) {
    toast(err.message, 'error');
  }
  await loadVersions();
}

async function deleteVersion(version) {
  if (!confirm(`Delete local version ${version.id.slice(0, 8)}?`)) return;
  try {
    await api(`/versions/${encodeURIComponent(version.id)}`, { method: 'DELETE' });
    toast('Version deleted');
    await loadVersions();
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function backupCurrentSource() {
  if (!S.versionsSource) return;
  await backupSource(S.versionsSource);
}

async function testCurrentSource() {
  if (!S.versionsSource) return;
  await testSource(S.versionsSource);
}

async function testCurrentKeystone() {
  if (!S.versionsSource) return;
  try {
    const res = await api(
      `/sources/${encodeURIComponent(S.versionsSource.id)}/keystone/test`,
      { method: 'POST' }
    );
    toast(res.message, res.ok ? 'ok' : 'error');
  } catch (err) {
    toast(err.message, 'error');
  }
}

async function pruneCurrentSource() {
  if (!S.versionsSource) return;
  const keepText = prompt('Keep how many newest versions?', '10');
  if (keepText === null) return;
  const keep = Number(keepText);
  if (!Number.isInteger(keep) || keep < 0) {
    return toast('Keep must be a non-negative integer', 'error');
  }
  if (!confirm(`Delete every version of '${S.versionsSource.name}' older than the newest ${keep}?`)) {
    return;
  }
  try {
    const report = await api(`/sources/${encodeURIComponent(S.versionsSource.id)}/prune`, {
      method: 'POST',
      body: { keep, dry_run: false },
    });
    toast(`Pruned ${report.deleted.length} version(s), freed ${bytes(report.freed_bytes)}`, 'ok');
    await loadVersions();
  } catch (err) {
    toast(err.message, 'error');
  }
}

// ── Login ────────────────────────────────────────────────────────────────

let loginMode = 'password';

function initLogin() {
  const session = S.session || {};
  if (session.authenticated) {
    location.replace(nextPath());
    return;
  }
  if (!session.login_enabled) {
    loginMode = 'token';
  }
  paintLoginMode();
}

function toggleLoginMode() {
  loginMode = loginMode === 'password' ? 'token' : 'password';
  paintLoginMode();
}

function paintLoginMode() {
  const session = S.session || {};
  const passwordMode = loginMode === 'password';
  $('password-row').hidden = !passwordMode;
  $('token-row').hidden = passwordMode;
  $('login-alt').hidden = !(session.login_enabled && session.token_enabled);

  if (passwordMode) {
    $('login-submit').textContent = 'Sign in';
    $('login-hint').textContent = 'Use the password from VUCKUP_ADMIN_PASSWORD.';
    $('login-alt').textContent = 'Use an API token instead';
  } else {
    $('login-submit').textContent = 'Continue';
    $('login-hint').textContent =
      'Paste the VUCKUP_API_TOKEN value. It is kept in this browser only.';
    $('login-alt').textContent = 'Use the admin password instead';
  }
  if (!session.login_enabled && !session.token_enabled) {
    $('login-hint').textContent = 'This instance does not require a login.';
  }
}

function nextPath() {
  const next = new URLSearchParams(location.search).get('next');
  return next && next.startsWith('/') && !next.startsWith('//') ? next : '/';
}

async function submitLogin(event) {
  event.preventDefault();
  const error = $('login-error');
  error.hidden = true;
  const passwordMode = loginMode === 'password';
  try {
    if (passwordMode) {
      await api('/auth/login', {
        method: 'POST',
        body: { password: $('login-password').value },
      });
    } else {
      const token = $('login-token').value.trim();
      if (!token) throw new Error('Enter an API token.');
      S.token = token;
      localStorage.setItem('vuckup.token', token);
      const session = await api('/auth/session');
      if (session.auth_required && !session.authenticated) {
        S.token = '';
        localStorage.removeItem('vuckup.token');
        throw new Error('That API token was rejected.');
      }
      S.session = session;
    }
    location.replace(nextPath());
  } catch (err) {
    error.textContent = err.message;
    error.hidden = false;
  }
}

// ── Helpers ──────────────────────────────────────────────────────────────

function el(tag, className = '', text = null) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== null) node.textContent = text;
  return node;
}

function button(label, className, onClick) {
  const node = el('button', className, label);
  node.type = 'button';
  node.addEventListener('click', onClick);
  return node;
}

function linkButton(label, className, href) {
  const node = el('a', className, label);
  node.href = href;
  return node;
}

function statusCell(status) {
  const cell = el('td');
  const kind = status === 'completed' ? 'ok' : status === 'failed' ? 'bad' : 'warn';
  const badge = el('span', `badge ${kind}`, status);
  badge.prepend(el('span', 'dot'));
  cell.appendChild(badge);
  return cell;
}

function errorRow(cols, message) {
  const row = el('tr');
  const cell = el('td', 'error', message);
  cell.colSpan = cols;
  row.appendChild(cell);
  return row;
}

function engineLabel(engine) {
  if (engine === 'postgres') return 'PostgreSQL';
  if (engine === 'sqlite') return 'SQLite';
  return 'MySQL / MariaDB';
}

function blankOrNull(value) {
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

function bytes(value) {
  const n = Number(value) || 0;
  if (n < 1024) return `${n} B`;
  const units = ['KB', 'MB', 'GB', 'TB', 'PB'];
  let size = n / 1024;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size.toFixed(size >= 10 ? 0 : 1)} ${units[unit]}`;
}

function fmtDate(value) {
  if (!value) return '—';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString();
}

// Compact "Dec 18, 02:30" for table cells.
function fmtShortDate(value) {
  if (!value) return '—';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

let toastSeq = 0;
function toast(message, kind = 'ok') {
  const text = cleanError(message);
  const node = el('div', `toast ${kind === 'ok' ? '' : kind}`, text);
  node.dataset.id = String(++toastSeq);
  $('toasts').appendChild(node);
  setTimeout(() => node.remove(), 6500);
}
