// Ambiente dos scripts: `pm`, `console`, `pm.expect`, CryptoJS e os nomes antigos do Postman.
// Recebe as funções nativas e devolve só o que o lado Rust precisa chamar.
(function (native, inputJson, responseText) {
  'use strict';
  const input = JSON.parse(inputJson);
  const T = (en, pt) => (input.pt ? pt : en);
  const post = input.phase === 'post';
  const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);

  // ------------------------------------------------------------ erros e console

  class Skip {}

  function explain(e) {
    if (e instanceof Skip) return '';
    if (!(e instanceof Error)) return typeof e === 'string' ? e : show(e);
    const at = /\(?script:(\d+)/.exec(e.stack || '');
    return `${e.name}: ${e.message}` + (at ? ` (${T('line', 'linha')} ${at[1]})` : '');
  }

  function show(v) {
    if (typeof v === 'string') return v;
    if (v instanceof Error) return explain(v);
    if (typeof v === 'function') return `[function ${v.name || 'anonymous'}]`;
    if (v === null || typeof v !== 'object') return String(v);
    try {
      const text = JSON.stringify(v, (_, x) =>
        x instanceof Map ? Object.fromEntries(x) : x instanceof Set ? [...x] : typeof x === 'bigint' ? String(x) : x, 2);
      return text === undefined ? String(v) : text;
    } catch (_) {
      return Object.prototype.toString.call(v);
    }
  }

  const logger = level => (...args) => native.log(level, args.map(show).join(' '));
  const console = {
    log: logger('log'), info: logger('info'), debug: logger('log'), trace: logger('log'),
    warn: logger('warn'), error: logger('error'),
    table: logger('log'), dir: logger('log'), clear: () => native.clearLog(),
  };
  const unsupported = what => {
    throw new Error(T(`${what} is not supported in Requester`, `${what} não é suportado no Requester`));
  };

  // ------------------------------------------------------------ variáveis

  const ops = [];
  const flat = v => (v === undefined || v === null ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v));

  class VariableScope {
    #values; #scope;
    constructor(values, scope, name) {
      this.#values = new Map(Object.entries(values || {}));
      this.#scope = scope;
      if (name !== undefined) this.name = name;
    }
    get(key) { return this.#values.get(String(key)); }
    has(key) { return this.#values.has(String(key)); }
    set(key, value) {
      key = String(key).trim();
      if (!key) throw new Error(T('The variable needs a name', 'A variável precisa de um nome'));
      this.#values.set(key, value);
      if (this.#scope) ops.push([this.#scope, key, flat(value)]);
    }
    unset(key) {
      this.#values.delete(String(key));
      if (this.#scope) ops.push([this.#scope, String(key), null]);
    }
    clear() {
      this.#values.clear();
      if (this.#scope) ops.push([this.#scope, null, null]);
    }
    toObject() { return Object.fromEntries(this.#values); }
    toJSON() { return this.toObject(); }
    replaceIn(text) { return replaceIn(text); }
  }

  const environment = new VariableScope(input.environment, 'env', input.environmentName);
  const globals = new VariableScope(input.globals, 'global');
  const collection = new VariableScope(input.collection, 'collection');
  const folder = new VariableScope(input.folder, null);
  const locals = new VariableScope(input.locals, null);
  // Da maior para a menor prioridade, como no envio.
  const layers = [locals, environment, folder, collection, globals];
  const merged = () => Object.assign({}, ...layers.map(l => l.toObject()).reverse());
  const flatMerged = () => JSON.stringify(Object.fromEntries(Object.entries(merged()).map(([k, v]) => [k, flat(v)])));

  function replaceIn(text) {
    if (text !== null && typeof text === 'object') return JSON.parse(replaceIn(JSON.stringify(text)));
    return typeof text === 'string' ? native.resolve(text, flatMerged()) : text;
  }

  const variables = {
    get(key) { const l = layers.find(l => l.has(key)); return l && l.get(key); },
    has: key => layers.some(l => l.has(key)),
    set: (key, value) => locals.set(key, value),
    unset: key => locals.unset(key),
    clear: () => locals.clear(),
    toObject: merged,
    toJSON: merged,
    replaceIn,
  };

  // ------------------------------------------------------------ listas, URL e request

  class PropertyList {
    #fold;
    constructor(items, ignoreCase) {
      this.#fold = ignoreCase ? s => String(s).toLowerCase() : String;
      this.members = [];
      this.assimilate(items);
    }
    #parse(item, value) {
      if (typeof item === 'string') {
        if (value !== undefined) return { key: item, value: flat(value) };
        const i = item.indexOf(':') < 0 ? item.indexOf('=') : item.indexOf(':');
        return i < 0 ? { key: item.trim(), value: '' } : { key: item.slice(0, i).trim(), value: item.slice(i + 1).trim() };
      }
      const raw = item.value === undefined && item.src !== undefined ? {} : { value: item.value === null ? null : flat(item.value) };
      return { ...item, key: flat(item.key === undefined ? item.name : item.key), ...raw };
    }
    #match(key) { const k = this.#fold(key); return m => this.#fold(m.key) === k; }
    assimilate(items) {
      if (items === undefined || items === null) return;
      if (items instanceof PropertyList) items = items.members;
      if (Array.isArray(items)) items.forEach(i => this.add(i));
      else if (typeof items === 'object') Object.entries(items).forEach(([key, value]) => this.add({ key, value }));
      else String(items).split(/\r?\n/).filter(Boolean).forEach(l => this.add(l));
    }
    add(item, value) { this.members.push(this.#parse(item, value)); }
    append(item, value) { this.add(item, value); }
    prepend(item, value) { this.members.unshift(this.#parse(item, value)); }
    upsert(item, value) {
      const next = this.#parse(item, value);
      const i = this.members.findIndex(this.#match(next.key));
      if (i < 0) this.members.push(next); else this.members[i] = next;
    }
    remove(key) {
      const gone = typeof key === 'function' ? key : this.#match(typeof key === 'object' ? key.key : key);
      this.members = this.members.filter(m => !gone(m));
    }
    clear() { this.members = []; }
    one(key) { return this.members.findLast(this.#match(key)); }
    get(key) { const m = this.members.findLast(m => !m.disabled && this.#match(key)(m)); return m && m.value; }
    has(key, value) { return this.members.some(m => this.#match(key)(m) && (value === undefined || m.value === value)); }
    all() { return [...this.members]; }
    idx(i) { return this.members[i]; }
    indexOf(key) { return this.members.findIndex(this.#match(key)); }
    count() { return this.members.length; }
    each(f) { this.members.forEach(f); }
    forEach(f) { this.members.forEach(f); }
    map(f) { return this.members.map(f); }
    filter(f) { return this.members.filter(f); }
    find(f) { return this.members.find(f); }
    reduce(f, start) { return this.members.reduce(f, start); }
    toObject() { return Object.fromEntries(this.members.filter(m => !m.disabled).map(m => [m.key, m.value])); }
    toString() { return this.members.map(m => `${m.key}: ${m.value}`).join('\n'); }
    toJSON() { return this.members; }
    [Symbol.iterator]() { return this.members[Symbol.iterator](); }
  }

  // Só o que quebraria a URL; o resto o envio codifica.
  const protect = s => String(s).replace(/[&#+]/g, encodeURIComponent);

  class Query extends PropertyList {
    constructor(text) {
      super([], false);
      if (text) this.members = text.split('&').map(p => {
        const i = p.indexOf('=');
        return i < 0 ? { key: p, value: null } : { key: p.slice(0, i), value: p.slice(i + 1) };
      });
    }
    static clean(item, value) {
      if (typeof item === 'string' && value === undefined) return item;
      const o = typeof item === 'string' ? { key: item, value } : item;
      return { ...o, key: protect(flat(o.key)), value: o.value === null ? null : protect(flat(o.value)) };
    }
    add(item, value) { super.add(Query.clean(item, value)); }
    upsert(item, value) { super.upsert(Query.clean(item, value)); }
    toString() {
      return this.members.filter(m => !m.disabled).map(m => (m.value === null ? m.key : `${m.key}=${m.value}`)).join('&');
    }
  }

  class Url {
    constructor(url, pathVariables) {
      this.variables = new PropertyList(pathVariables, false);
      this.update(url);
    }
    update(url) {
      if (url !== null && typeof url === 'object' && !(url instanceof Url) && typeof url.raw === 'string') url = url.raw;
      let text = String(url === undefined || url === null ? '' : url);
      const cut = mark => {
        const i = text.indexOf(mark);
        if (i < 0) return null;
        const rest = text.slice(i + 1);
        text = text.slice(0, i);
        return rest;
      };
      this.hash = cut('#');
      this.query = new Query(cut('?'));
      const scheme = text.indexOf('://');
      this.protocol = scheme < 0 ? '' : text.slice(0, scheme);
      const [host, ...path] = (scheme < 0 ? text : text.slice(scheme + 3)).split('/');
      this.host = [host];
      this.path = path;
    }
    getHost() { return [].concat(this.host).join('.'); }
    getRemote() { return this.getHost(); }
    getPath() { const p = [].concat(this.path).join('/'); return p.startsWith('/') ? p : `/${p}`; }
    getQueryString() { return this.query.toString(); }
    getPathWithQuery() { const q = this.getQueryString(); return this.getPath() + (q ? `?${q}` : ''); }
    addQueryParams(p) {
      (Array.isArray(p) ? p : typeof p === 'string' ? new Query(p).members : [p]).forEach(i => this.query.add(i));
    }
    removeQueryParams(keys) { [].concat(keys).forEach(k => this.query.remove(k)); }
    toString() {
      const path = [].concat(this.path).join('/');
      const q = this.getQueryString();
      return (this.protocol ? `${this.protocol}://` : '') + this.getHost() + (path || this.path.length ? `/${typeof this.path === 'string' ? path.replace(/^\//, '') : path}` : '')
        + (q ? `?${q}` : '') + (this.hash === null ? '' : `#${this.hash}`);
    }
    toJSON() { return this.toString(); }
  }

  class Body {
    constructor(body) { this.update(body); }
    update(body) {
      for (const k of Object.keys(this)) delete this[k];
      this.mode = undefined;
      if (body === undefined || body === null) return;
      if (typeof body === 'string') { this.mode = 'raw'; this.raw = body; return; }
      Object.assign(this, body);
      for (const list of ['urlencoded', 'formdata']) {
        if (this[list] === undefined) continue;
        this[list] = typeof this[list] === 'string' ? new PropertyList(new Query(this[list]).members) : new PropertyList(this[list]);
      }
      if (!this.mode) this.mode = ['raw', 'urlencoded', 'formdata', 'graphql', 'file'].find(m => this[m] !== undefined);
    }
    isEmpty() { return !this.mode || !this[this.mode]; }
    toString() {
      if (this.mode === 'raw') return flat(this.raw);
      if (this.mode === 'urlencoded') return this.urlencoded.map(m => `${encodeURIComponent(m.key)}=${encodeURIComponent(m.value)}`).join('&');
      return this.mode === 'graphql' ? JSON.stringify(this.graphql) : '';
    }
    toJSON() {
      if (!this.mode) return null;
      const out = { ...this };
      if (out.mode === 'raw') {
        out.raw = flat(out.raw);
        // Sem linguagem declarada, um JSON válido é tratado como JSON.
        if (!out.options && /^\s*[{[]/.test(out.raw)) {
          try { JSON.parse(out.raw); out.options = { raw: { language: 'json' } }; } catch (_) { /* texto comum */ }
        }
      }
      if (out.graphql && typeof out.graphql.variables === 'object') {
        out.graphql = { ...out.graphql, variables: flat(out.graphql.variables) };
      }
      return out;
    }
  }

  class Request {
    #url; #headers; #body;
    constructor(r) {
      if (typeof r === 'string' || r instanceof Url) r = { url: r };
      const raw = r.url !== null && typeof r.url === 'object' && !(r.url instanceof Url) ? r.url : {};
      this.method = String(r.method || 'GET').toUpperCase();
      this.#url = new Url(r.url, raw.variable || (r.url instanceof Url ? r.url.variables : undefined));
      this.headers = r.header === undefined ? r.headers : r.header;
      this.#body = new Body(r.body instanceof Body ? r.body.toJSON() : r.body);
      this.auth = r.auth;
      if (r.name) this.name = r.name;
      if (r.id) this.id = r.id;
    }
    get url() { return this.#url; }
    set url(v) { this.#url.update(v); }
    get headers() { return this.#headers; }
    set headers(v) { this.#headers = v instanceof PropertyList ? v : new PropertyList(v, true); }
    get body() { return this.#body; }
    set body(v) { this.#body.update(v instanceof Body ? v.toJSON() : v); }
    addHeader(h, v) { this.#headers.add(h, v); }
    upsertHeader(h) { this.#headers.upsert(h); }
    removeHeader(name) { this.#headers.remove(name); }
    getHeaders() { return this.#headers.toObject(); }
    toJSON() {
      return {
        method: String(this.method),
        url: { raw: this.#url.toString(), variable: this.#url.variables.members },
        header: this.#headers.members,
        body: this.#body.toJSON(),
        auth: this.auth,
      };
    }
  }

  // ------------------------------------------------------------ asserções

  class AssertionError extends Error {
    get name() { return 'AssertionError'; }
  }

  const brief = v => {
    const text = typeof v === 'string' ? `'${v}'` : v instanceof RegExp ? String(v)
      : v !== null && typeof v === 'object' && !(v instanceof Error) ? show(v).replace(/\s*\n\s*/g, ' ') : show(v);
    return text.length > 160 ? `${text.slice(0, 160)}…` : text;
  };
  const typeOf = v => {
    if (v === null) return 'null';
    if (typeof v !== 'object') return typeof v;
    return Object.prototype.toString.call(v).slice(8, -1).toLowerCase();
  };

  function same(a, b) {
    if (a === b || (a !== a && b !== b)) return true;
    if (typeof a !== 'object' || typeof b !== 'object' || !a || !b || typeOf(a) !== typeOf(b)) return false;
    if (a instanceof Date) return a.getTime() === b.getTime();
    if (a instanceof RegExp) return String(a) === String(b);
    if (a instanceof Map || a instanceof Set) return same([...a], [...b]);
    const keys = Object.keys(a);
    return (!Array.isArray(a) || a.length === b.length) && keys.length === Object.keys(b).length
      && keys.every(k => own(b, k) && same(a[k], b[k]));
  }

  const CHAINS = new Set(['to', 'be', 'been', 'is', 'that', 'which', 'and', 'has', 'have', 'with', 'at', 'of', 'same', 'but', 'does', 'still', 'also']);
  const FLAGS = new Set(['not', 'deep', 'nested', 'own', 'ordered', 'any', 'all']);
  const ALIASES = {
    an: 'a', includes: 'include', contain: 'include', contains: 'include', equals: 'equal', eq: 'equal', eqls: 'eql',
    gt: 'above', greaterThan: 'above', gte: 'least', greaterThanOrEqual: 'least', lt: 'below', lessThan: 'below',
    lte: 'most', lessThanOrEqual: 'most', instanceOf: 'instanceof', length: 'lengthOf', matches: 'match', key: 'keys',
    throws: 'throw', Throw: 'throw', satisfies: 'satisfy', approximately: 'closeTo', haveOwnProperty: 'ownProperty',
  };
  const STATES = {
    ok: [v => !!v, 'to be truthy'], true: [v => v === true, 'to be true'], false: [v => v === false, 'to be false'],
    null: [v => v === null, 'to be null'], undefined: [v => v === undefined, 'to be undefined'],
    NaN: [v => v !== v, 'to be NaN'], exist: [v => v !== null && v !== undefined, 'to exist'],
    empty: [v => {
      if (typeof v === 'string' || Array.isArray(v)) return v.length === 0;
      if (v instanceof Map || v instanceof Set) return v.size === 0;
      if (v === null || typeof v !== 'object') throw new AssertionError(`.empty cannot be used on ${brief(v)}`);
      return Object.keys(v).length === 0;
    }, 'to be empty'],
  };
  const measured = (s, v) => {
    const n = s.flags.lengthOf ? (v.length === undefined ? v.size : v.length) : v;
    if (typeof n !== 'number' && !(n instanceof Date)) throw new AssertionError(`expected ${brief(n)} to be a number or a date`);
    return n;
  };
  const compare = (word, f) => (s, v, n) => [f(measured(s, v), n), `to be ${word} ${brief(n)}`];
  const lookup = (v, path) => String(path).replace(/\[(\w+)\]/g, '.$1').split('.').filter(Boolean)
    .reduce((o, k) => (o[0] && o[1] !== null && o[1] !== undefined && k in Object(o[1]) ? [true, o[1][k]] : [false]), [true, v]);

  const METHODS = {
    a: (s, v, type) => [typeOf(v) === String(type).toLowerCase(), `to be a ${type}`],
    equal: (s, v, x) => [s.flags.deep ? same(v, x) : v === x, `to ${s.flags.deep ? 'deeply ' : ''}equal ${brief(x)}`],
    eql: (s, v, x) => [same(v, x), `to deeply equal ${brief(x)}`],
    include(s, v, x) {
      const eq = s.flags.deep ? same : (a, b) => a === b || (a !== a && b !== b);
      let found;
      if (typeof v === 'string') found = v.includes(String(x));
      else if (Array.isArray(v)) found = v.some(i => eq(i, x));
      else if (v instanceof Set) found = [...v].some(i => eq(i, x));
      else if (v !== null && typeof v === 'object' && x !== null && typeof x === 'object') {
        found = Object.keys(x).every(k => { const [has, got] = s.flags.nested ? lookup(v, k) : [k in v, v[k]]; return has && eq(got, x[k]); });
      } else throw new AssertionError(`.include cannot be used on ${brief(v)}`);
      return [found, `to include ${brief(x)}`];
    },
    above: compare('above', (a, b) => a > b), least: compare('at least', (a, b) => a >= b),
    below: compare('below', (a, b) => a < b), most: compare('at most', (a, b) => a <= b),
    within: (s, v, a, b) => { const n = measured(s, v); return [n >= a && n <= b, `to be within ${a}..${b}`]; },
    closeTo: (s, v, x, d) => [Math.abs(v - x) <= d, `to be close to ${x} +/- ${d}`],
    instanceof: (s, v, c) => [v instanceof c, `to be an instance of ${c.name}`],
    property(s, v, key, ...rest) {
      if (v === null || v === undefined) throw new AssertionError(`expected ${brief(v)} to have property ${brief(key)}`);
      const [has, got] = s.flags.nested ? lookup(v, key) : s.flags.own ? [own(v, key), v[key]] : [key in Object(v), v[key]];
      const match = !rest.length || (s.flags.deep ? same(got, rest[0]) : got === rest[0]);
      return [has && match, `to have property ${brief(key)}${rest.length ? ` of ${brief(rest[0])}, but got ${brief(got)}` : ''}`, has ? { value: got } : undefined];
    },
    ownProperty: (s, v, key, ...rest) => METHODS.property({ flags: { ...s.flags, own: true } }, v, key, ...rest),
    lengthOf: (s, v, n) => {
      const size = v === null || v === undefined ? undefined : v.length === undefined ? v.size : v.length;
      return [size === n, `to have a length of ${n}, but got ${size}`];
    },
    match: (s, v, re) => [re.test(v), `to match ${re}`],
    string: (s, v, x) => [typeof v === 'string' && v.includes(x), `to contain ${brief(x)}`],
    keys(s, v, ...keys) {
      keys = keys.length === 1 && typeof keys[0] === 'object' ? (Array.isArray(keys[0]) ? keys[0] : Object.keys(keys[0])) : keys;
      const actual = v instanceof Map ? [...v.keys()] : Object.keys(Object(v));
      const hit = keys.filter(k => actual.includes(v instanceof Map ? k : String(k))).length;
      const ok = s.flags.any ? hit > 0 : hit === keys.length && (s.flags.contains || actual.length === keys.length);
      return [ok, `to have ${s.flags.any ? 'any of ' : ''}keys ${brief(keys)}`];
    },
    members(s, v, list) {
      const eq = s.flags.deep ? same : (a, b) => a === b;
      if (!Array.isArray(v) || !Array.isArray(list)) throw new AssertionError('.members needs arrays');
      if (s.flags.ordered) return [(s.flags.contains || v.length === list.length) && list.every((x, i) => eq(v[i], x)), `to have ordered members ${brief(list)}`];
      const left = [...v];
      const all = list.every(x => { const i = left.findIndex(y => eq(y, x)); return i >= 0 && left.splice(i, 1); });
      return [all && (s.flags.contains || !left.length), `to have the members ${brief(list)}`];
    },
    oneOf: (s, v, list) => [list.some(x => (s.flags.deep ? same(v, x) : s.flags.contains ? v.includes(x) : v === x)), `to be one of ${brief(list)}`],
    throw(s, f, type, pattern) {
      let error, threw = false;
      try { f(); } catch (e) { threw = true; error = e; }
      if (typeof type !== 'function') [type, pattern] = [undefined, type];
      const text = error instanceof Error ? error.message : String(error);
      const ok = threw && (!type || error instanceof type)
        && (pattern === undefined || (pattern instanceof RegExp ? pattern.test(text) : text.includes(pattern)));
      return [ok, `to throw ${type ? type.name : 'an error'}${pattern === undefined ? '' : ` matching ${brief(pattern)}`}${threw ? `, but it threw ${brief(text)}` : ''}`, threw ? { value: error } : undefined];
    },
    respondTo: (s, v, m) => [typeof (typeof v === 'function' && !s.flags.itself ? v.prototype : v)[m] === 'function', `to respond to ${brief(m)}`],
    satisfy: (s, v, f) => [!!f(v), 'to satisfy the given function'],
    // Para `pm.expect(pm.response).to.have.status(200)`.
    status: (s, v, x) => [typeof x === 'number' ? v.code === x : v.status === x, `to have status ${brief(x)}, but got ${v.code} ${v.status}`],
    header(s, v, name, ...rest) {
      const got = v.headers.get(name);
      return [got !== undefined && (!rest.length || got === rest[0]), `to have header ${brief(name)}${rest.length ? ` with value ${brief(rest[0])}, but got ${brief(got)}` : ''}`];
    },
    body(s, v, ...rest) {
      const text = v.text();
      return [!rest.length ? text !== '' : rest[0] instanceof RegExp ? rest[0].test(text) : text === rest[0], `to have body ${rest.length ? brief(rest[0]) : ''}`];
    },
    jsonBody(s, v, ...rest) {
      let json;
      try { json = v.json(); } catch (_) { return [false, 'to have a JSON body']; }
      if (!rest.length) return [true, 'to have a JSON body'];
      if (typeof rest[0] === 'object') return [same(json, rest[0]), `to have the JSON body ${brief(rest[0])}`];
      const [has, got] = lookup(json, rest[0]);
      return [has && (rest.length < 2 || same(got, rest[1])), `to have ${brief(rest[0])} in the JSON body${rest.length > 1 ? ` equal to ${brief(rest[1])}, but got ${brief(got)}` : ''}`];
    },
  };

  // Nomes desconhecidos falham em vez de passar em silêncio.
  function assertion(value, message, flags) {
    const s = { flags: flags || {} };
    const check = ([ok, text, next]) => {
      if (ok === !!s.flags.not) {
        const subject = value && value.isResponse ? 'response' : brief(value);
        throw new AssertionError(`${message ? `${message}: ` : ''}expected ${subject} ${s.flags.not ? text.replace(/^to /, 'to not ') : text}`);
      }
      return next && !s.flags.not ? assertion(next.value, message) : self;
    };
    const self = new Proxy({}, {
      get(_, name) {
        if (typeof name === 'symbol' || name === 'then' || name === 'toJSON') return undefined;
        if (CHAINS.has(name)) return self;
        if (FLAGS.has(name)) return assertion(value, message, { ...s.flags, [name]: true });
        const method = own(ALIASES, name) ? ALIASES[name] : name;
        if (value && value.isResponse && own(RESPONSE, method)) return check(RESPONSE[method](value));
        if (own(STATES, name)) return check([STATES[name][0](value), STATES[name][1]]);
        if (!own(METHODS, method)) throw new Error(T(`Unsupported assertion: .${name}`, `Asserção não suportada: .${name}`));
        const call = (...args) => check(METHODS[method](s, value, ...args));
        const extra = { include: 'contains', lengthOf: 'lengthOf', a: 'a' }[method];
        if (!extra) return call;
        const chained = assertion(value, message, { ...s.flags, [extra]: true });
        return new Proxy(call, { get: (_, next) => chained[next] });
      },
    });
    return self;
  }

  const range = (low, word) => r => [Math.floor(r.code / 100) === low, `to be ${word}, but got ${r.code}`];
  const code = (n, word) => r => [r.code === n, `to be ${word} (${n}), but got ${r.code}`];
  const RESPONSE = {
    ok: range(2, 'successful'), success: range(2, 'successful'), info: range(1, 'informational'), redirection: range(3, 'a redirect'),
    clientError: range(4, 'a client error'), serverError: range(5, 'a server error'),
    error: r => [r.code >= 400, `to be an error, but got ${r.code}`],
    accepted: code(202, 'accepted'), badRequest: code(400, 'a bad request'), unauthorized: code(401, 'unauthorized'),
    forbidden: code(403, 'forbidden'), notFound: code(404, 'not found'), rateLimited: code(429, 'rate limited'),
    json: r => METHODS.jsonBody({}, r), withBody: r => [r.text() !== '', 'to have a body'],
  };

  const expect = (value, message) => assertion(value, message);
  expect.fail = message => { throw new AssertionError(message || 'expect.fail()'); };

  // ------------------------------------------------------------ resposta

  class Response {
    #text;
    constructor(r, text) {
      this.#text = text;
      this.code = r.code;
      this.status = r.status;
      this.headers = new PropertyList(r.headers.map(([key, value]) => ({ key, value })), true);
      this.responseTime = r.time;
      this.responseSize = r.size;
      Object.defineProperty(this, 'isResponse', { value: true });
    }
    get to() { return assertion(this); }
    text() { return this.#text; }
    reason() { return this.status; }
    size() { return { body: this.responseSize, header: 0, total: this.responseSize }; }
    json() {
      try { return JSON.parse(this.#text); } catch (e) {
        throw new SyntaxError(T(`The response is not valid JSON: ${e.message}`, `A resposta não é um JSON válido: ${e.message}`));
      }
    }
    toJSON() {
      return { code: this.code, status: this.status, headers: this.headers, responseTime: this.responseTime, body: this.#text };
    }
  }

  // ------------------------------------------------------------ tempo e rede

  let nextId = 1;
  const timers = new Map();
  const calls = new Map();
  const arm = (f, ms, args, repeat) => {
    if (typeof f !== 'function') throw new TypeError('setTimeout: function expected');
    const id = nextId++;
    ms = Math.max(0, Number(ms) || 0);
    timers.set(id, { f, args, ms, repeat });
    native.timer(id, ms);
    return id;
  };
  const disarm = id => { if (timers.delete(id)) native.cancelTimer(id); };

  function sendRequest(request, callback) {
    const promise = new Promise((resolve, reject) => {
      const r = new Request(request);
      const id = nextId++;
      const error = native.send(id, JSON.stringify(r), flatMerged());
      if (error) reject(new Error(error)); else calls.set(id, { resolve, reject });
    });
    if (typeof callback !== 'function') return promise;
    return promise.then(r => callback(null, r), e => callback(e));
  }

  // ------------------------------------------------------------ testes

  function test(name, f) {
    const id = native.testStart(String(name));
    if (typeof f !== 'function') return native.testEnd(id, 'skipped', '');
    let over = false;
    const end = error => {
      if (over) return;
      over = true;
      native.testEnd(id, error === undefined || error === null ? 'passed' : 'failed', error === undefined || error === null ? '' : explain(error));
    };
    try {
      if (f.length > 0) { f(end); return pm; }
      const result = f();
      if (result && typeof result.then === 'function') result.then(() => end(), e => end(e === undefined ? 'rejected' : e));
      else end();
    } catch (e) { end(e === undefined ? 'undefined' : e); }
    return pm;
  }
  test.skip = name => { native.testEnd(native.testStart(String(name)), 'skipped', ''); return pm; };

  // ------------------------------------------------------------ pm

  let skipped = false;
  const original = input.request;
  const request = new Request(original);
  request.name = input.name;
  request.id = input.id;
  const before = JSON.stringify(request);
  const response = post ? new Response(input.response, responseText) : undefined;
  const later = what => () => console.warn(T(`${what} only works in the Postman runner and was ignored`, `${what} só funciona no runner do Postman e foi ignorado`));

  const pm = {
    info: { eventName: post ? 'test' : 'prerequest', iteration: 0, iterationCount: 1, requestName: input.name, requestId: input.id },
    variables, environment, globals, collectionVariables: collection,
    iterationData: { get: () => undefined, has: () => false, toObject: () => ({}) },
    request, response, test, expect, sendRequest,
    cookies: {
      get: name => input.cookies[name], has: name => own(input.cookies, name), toObject: () => ({ ...input.cookies }),
      jar: () => unsupported('pm.cookies.jar()'),
    },
    execution: {
      skipRequest() {
        if (post) return;
        skipped = true;
        throw new Skip();
      },
      setNextRequest: later('pm.execution.setNextRequest'),
      runRequest: () => unsupported('pm.execution.runRequest()'),
      location: Object.assign([input.name], { current: input.name }),
    },
    visualizer: { set: later('pm.visualizer'), clear() {} },
    require: name => unsupported(`pm.require('${name}')`),
  };

  // ------------------------------------------------------------ CryptoJS (hash, HMAC e codificações)

  class WordArray {
    constructor(hex) { Object.defineProperty(this, 'hex', { value: hex }); this.sigBytes = hex.length / 2; }
    toString(encoder) { return (encoder || Hex).stringify(this); }
    concat(other) { return new WordArray(this.hex + other.hex); }
  }
  const Hex = { stringify: w => w.hex, parse: s => new WordArray(String(s).toLowerCase()) };
  const Utf8 = { stringify: w => native.hexToUtf8(w.hex), parse: s => new WordArray(native.utf8ToHex(String(s))) };
  const Latin1 = {
    stringify: w => (w.hex.match(/../g) || []).map(b => String.fromCharCode(parseInt(b, 16))).join(''),
    parse: s => new WordArray([...String(s)].map(c => {
      const n = c.charCodeAt(0);
      if (n > 255) throw new Error('character out of the Latin1 range');
      return n.toString(16).padStart(2, '0');
    }).join('')),
  };
  const Base64 = { stringify: w => native.hexToBase64(w.hex), parse: s => new WordArray(native.base64ToHex(String(s))) };
  const words = v => (v instanceof WordArray ? v : Utf8.parse(v));
  const CryptoJS = { enc: { Hex, Utf8, Latin1, Base64 } };
  for (const name of ['MD5', 'SHA1', 'SHA256', 'SHA384', 'SHA512']) {
    CryptoJS[name] = data => new WordArray(native.hash(name, words(data).hex));
    CryptoJS[`Hmac${name}`] = (data, key) => new WordArray(native.hmac(name, words(key).hex, words(data).hex));
  }
  for (const name of ['AES', 'DES', 'TripleDES', 'PBKDF2']) {
    const no = () => unsupported(`CryptoJS.${name}`);
    CryptoJS[name] = Object.assign(no, { encrypt: no, decrypt: no });
  }

  const modules = { 'crypto-js': CryptoJS, chai: { expect }, uuid: { v4: () => native.resolve('{{$uuid}}', '{}') } };

  // ------------------------------------------------------------ globais, com os nomes antigos do Postman

  const tests = {};
  const scopeCalls = (name, scope) => ({
    [`set${name}Variable`]: (k, v) => scope.set(k, v), [`get${name}Variable`]: k => scope.get(k),
    [`clear${name}Variable`]: k => scope.unset(k), [`clear${name}Variables`]: () => scope.clear(),
  });
  const visible = {
    pm, console, CryptoJS, tests,
    // O Insomnia usa quase a mesma API.
    insomnia: Object.assign(Object.create(pm), { baseEnvironment: collection }),
    postman: {
      ...scopeCalls('Environment', environment), ...scopeCalls('Global', globals),
      setNextRequest: later('postman.setNextRequest'),
      getResponseHeader: name => response && response.headers.get(name),
    },
    environment: environment.toObject(), globals: globals.toObject(),
    request: { id: input.id, name: input.name, method: request.method, url: String(request.url), headers: request.headers.toObject(), data: request.body.toString() },
    setTimeout: (f, ms, ...args) => arm(f, ms, args, false), setInterval: (f, ms, ...args) => arm(f, ms, args, true),
    setImmediate: (f, ...args) => arm(f, 0, args, false),
    clearTimeout: disarm, clearInterval: disarm, clearImmediate: disarm,
    btoa: s => Base64.stringify(Latin1.parse(s)), atob: s => Latin1.stringify(Base64.parse(s)),
    require(name) { return own(modules, name) ? modules[name] : unsupported(`require('${name}')`); },
  };
  if (post) {
    Object.assign(visible, {
      responseBody: responseText, responseTime: input.response.time, responseHeaders: response.headers.toObject(),
      responseCode: { code: response.code, name: response.status },
    });
  }
  for (const [name, value] of Object.entries(visible)) {
    Object.defineProperty(globalThis, name, { value, writable: true, configurable: true, enumerable: false });
  }

  return {
    explain,
    skipped: () => skipped,
    start(f, settled) {
      f().then(() => settled(null), e => settled(explain(e) || null));
    },
    fire(id) {
      const t = timers.get(id);
      if (!t) return;
      if (t.repeat) native.timer(id, Math.max(1, t.ms)); else timers.delete(id);
      t.f(...t.args);
    },
    settle(id, error, json, text) {
      const call = calls.get(id);
      calls.delete(id);
      if (error !== null) call.reject(new Error(error)); else call.resolve(new Response(JSON.parse(json), text));
    },
    finish() {
      for (const [name, ok] of Object.entries(tests)) {
        native.testEnd(native.testStart(name), ok ? 'passed' : 'failed', ok ? '' : `AssertionError: expected ${brief(ok)} to be truthy`);
      }
      const keep = {};
      for (const [k, v] of Object.entries(locals.toObject())) {
        try { const text = JSON.stringify(v); if (text !== undefined) keep[k] = JSON.parse(text); } catch (_) { keep[k] = String(v); }
      }
      let changed = null;
      if (!post) {
        request.name = input.name;
        const after = JSON.stringify(request);
        if (after !== before) changed = JSON.parse(after);
      }
      return JSON.stringify({ ops, locals: keep, request: changed, skip: skipped });
    },
  };
})
