window.__ModuleLoader__.load({
	id: "dshx-auth-gate",
	factory: (require) => {
		var module = { exports: {} };
		var exports = module.exports;
		Object.defineProperty(exports, Symbol.toStringTag, { value: "Module" });
		let react = require("react");
		const { useState, useEffect, useCallback } = react;

		//#region styles
		const STYLE_ID = "dshx-gate-settings-style";
		const css = [
			/* panel scaffolding, mirroring the host's own section cards */
			".dxg{display:flex;flex-direction:column;gap:28px;padding:8px 0;max-width:none}",
			".dxg-title{margin:0 0 -4px;font-size:18px;font-weight:500;line-height:28px}",
			".dxg-group{display:flex;flex-direction:column;gap:10px}",
			".dxg-group h3{margin:0;font-size:13px;font-weight:500;line-height:22px}",
			".dxg-card{border:.5px solid var(--dsw-alias-settings-card-stroke);border-radius:var(--dsw-radius-xl);background:var(--dsw-alias-settings-card-fill);padding:0 16px}",
			".dxg-row{display:flex;align-items:center;gap:16px;padding:12px 0;border-bottom:.5px solid var(--dsw-alias-separator,#0000000f)}",
			".dxg-row:last-child{border-bottom:0}",
			".dxg-row-main{flex:1;min-width:0;display:flex;flex-direction:column;gap:2px}",
			".dxg-row-label{font-size:13px;line-height:20px}",
			".dxg-row-hint{font-size:12px;line-height:18px;color:var(--dsw-alias-label-secondary,#8b8f97)}",
			".dxg-input,.dxg-select{box-sizing:border-box;min-width:0;padding:5px 9px;font-size:13px;line-height:20px;color:inherit;background:var(--dsw-alias-fill-secondary,#00000008);border:.5px solid var(--dsw-alias-stroke,#0000001f);border-radius:8px;outline:none;font-family:inherit}",
			".dxg-input:focus,.dxg-select:focus{border-color:var(--dsw-alias-brand,#4d7cff)}",
			".dxg-input[data-size=md]{width:96px;text-align:right}",
			".dxg-input[data-size=lg]{width:320px}",
			".dxg-btn{padding:5px 12px;font-size:13px;line-height:20px;border-radius:8px;border:.5px solid var(--dsw-alias-stroke,#0000001f);background:var(--dsw-alias-fill-secondary,#00000008);color:inherit;cursor:pointer;font-family:inherit;white-space:nowrap}",
			".dxg-btn:hover:not(:disabled){background:var(--dsw-alias-fill-tertiary,#00000012)}",
			".dxg-btn:disabled{opacity:.5;cursor:default}",
			".dxg-btn[data-variant=primary]{background:var(--dsw-alias-brand,#4d7cff);border-color:transparent;color:#fff}",
			".dxg-btn[data-variant=danger]{color:#d64545;border-color:#d6454555}",
			".dxg-switch{position:relative;flex:0 0 auto;width:38px;height:22px;border-radius:11px;border:0;background:var(--dsw-alias-fill-tertiary,#0000001f);cursor:pointer;transition:background .15s}",
			".dxg-switch[data-on=true]{background:var(--dsw-alias-brand,#4d7cff)}",
			".dxg-switch::after{content:'';position:absolute;top:3px;left:3px;width:16px;height:16px;border-radius:50%;background:#fff;transition:transform .15s}",
			".dxg-switch[data-on=true]::after{transform:translateX(16px)}",
			".dxg-badge{display:inline-flex;align-items:center;gap:5px;font-size:12px;line-height:18px;color:var(--dsw-alias-label-secondary,#8b8f97)}",
			".dxg-badge::before{content:'';width:7px;height:7px;border-radius:50%;background:#c9ccd1}",
			".dxg-badge[data-on=true]{color:#2f9e44}",
			".dxg-badge[data-on=true]::before{background:#2f9e44}",
			".dxg-note{margin:12px 0;padding:9px 12px;font-size:12px;line-height:18px;border-radius:8px;background:#d69a281f;border:.5px solid #d69a2855;color:#a06a12}",
			".dxg-error{margin:12px 0;padding:9px 12px;font-size:12px;line-height:18px;border-radius:8px;background:#d645451f;border:.5px solid #d6454555;color:#b03030}",
			".dxg-ok{margin:12px 0;padding:9px 12px;font-size:12px;line-height:18px;border-radius:8px;background:#2f9e441f;border:.5px solid #2f9e4455;color:#2b7a3b}",
			".dxg-mono{font-family:var(--dsw-font-mono,ui-monospace,SFMono-Regular,Menlo,monospace);font-size:11.5px;word-break:break-all;color:var(--dsw-alias-label-secondary,#8b8f97)}",
			".dxg-list{display:flex;flex-direction:column}",
			".dxg-item{display:flex;align-items:center;gap:12px;padding:11px 0;border-bottom:.5px solid var(--dsw-alias-separator,#0000000f)}",
			".dxg-item:last-child{border-bottom:0}",
			".dxg-item-main{flex:1;min-width:0;display:flex;flex-direction:column;gap:2px}",
			".dxg-item-title{font-size:13px;line-height:20px;display:flex;align-items:center;gap:6px}",
			".dxg-item-sub{font-size:12px;line-height:18px;color:var(--dsw-alias-label-secondary,#8b8f97);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}",
			".dxg-tag{font-size:11px;line-height:16px;padding:0 5px;border-radius:5px;background:var(--dsw-alias-fill-tertiary,#00000012);color:var(--dsw-alias-label-secondary,#8b8f97)}",
			".dxg-actions{display:flex;align-items:center;gap:8px;padding:12px 0}",
			".dxg-spacer{flex:1}",
			".dxg-confirm{display:flex;align-items:center;gap:10px;margin:12px 0;padding:10px 12px;font-size:12px;line-height:18px;border-radius:8px;background:#d69a281f;border:.5px solid #d69a2855;color:#a06a12}",
		].join("\n");

		/**
		 * Mount the panel stylesheet once, and keep it alive across re-mounts.
		 * Kept in the document head rather than a React style node so the two
		 * tabs share it.
		 */
		function ensureStyle() {
			if (typeof document === "undefined") return;
			if (document.getElementById(STYLE_ID)) return;
			const style = document.createElement("style");
			style.id = STYLE_ID;
			style.textContent = css;
			document.head.appendChild(style);
		}
		//#endregion

		//#region api
		/** Same-origin admin API written by the host half. */
		const API = "/__gate/admin";

		/**
		 * Call one admin endpoint.
		 * @param path - endpoint below API.
		 * @param options - fetch options; `body` objects are JSON-encoded.
		 * @returns the parsed response body, throwing on `ok: false`.
		 */
		async function call(path, options = {}) {
			const init = { method: options.method ?? "GET", credentials: "same-origin", headers: {} };
			if (options.body !== undefined) {
				init.headers["content-type"] = "application/json";
				init.body = JSON.stringify(options.body);
			}
			const response = await fetch(`${API}/${path}`, init);
			let payload;
			try {
				payload = await response.json();
			} catch {
				throw new Error(`服务端返回了无法解析的内容（HTTP ${response.status}）`);
			}
			if (!response.ok || payload?.ok === false) {
				throw new Error(payload?.error || `请求失败（HTTP ${response.status}）`);
			}
			return payload;
		}
		//#endregion

		//#region helpers
		/**
		 * Render an ISO timestamp as a short local string.
		 * @param iso - ISO timestamp, possibly empty.
		 * @returns display text.
		 */
		function when(iso) {
			if (!iso) return "—";
			const at = new Date(iso);
			if (Number.isNaN(at.getTime())) return "—";
			const pad = (n) => String(n).padStart(2, "0");
			return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${pad(at.getHours())}:${pad(at.getMinutes())}`;
		}

		/**
		 * A labelled row inside a card.
		 * @param props - label, hint, children.
		 */
		function Row({ label, hint, children }) {
			return react.createElement(
				"div",
				{ className: "dxg-row" },
				react.createElement(
					"div",
					{ className: "dxg-row-main" },
					react.createElement("span", { className: "dxg-row-label" }, label),
					hint ? react.createElement("span", { className: "dxg-row-hint" }, hint) : null,
				),
				children,
			);
		}

		/**
		 * On/off control.
		 * @param props - checked, onChange, disabled.
		 */
		function Switch({ checked, onChange, disabled }) {
			return react.createElement("button", {
				type: "button",
				className: "dxg-switch",
				role: "switch",
				"aria-checked": checked ? "true" : "false",
				"data-on": checked ? "true" : "false",
				disabled: Boolean(disabled),
				onClick: () => onChange(!checked),
			});
		}

		/**
		 * Number or text field that reports on blur, so typing is not fought.
		 * @param props - value, onCommit, type, size, placeholder, min, max.
		 */
		function Field({ value, onCommit, type = "text", size = "md", placeholder, min, max, disabled }) {
			const [draft, setDraft] = useState(value === undefined || value === null ? "" : String(value));
			useEffect(() => {
				setDraft(value === undefined || value === null ? "" : String(value));
			}, [value]);
			const commit = () => {
				if (String(draft) === String(value ?? "")) return;
				onCommit(type === "number" ? (draft === "" ? "" : Number(draft)) : draft);
			};
			return react.createElement("input", {
				className: "dxg-input",
				"data-size": size,
				type,
				value: draft,
				min,
				max,
				placeholder,
				disabled: Boolean(disabled),
				onChange: (event) => setDraft(event.target.value),
				onBlur: commit,
				onKeyDown: (event) => {
					if (event.key === "Enter") event.currentTarget.blur();
					if (event.key === "Escape") {
						setDraft(value === undefined || value === null ? "" : String(value));
						event.currentTarget.blur();
					}
				},
			});
		}

		/**
		 * Dropdown over a fixed option list.
		 * @param props - value, options ({value,label}), onCommit.
		 */
		function Select({ value, options, onCommit }) {
			return react.createElement(
				"select",
				{ className: "dxg-select", value, onChange: (event) => onCommit(event.target.value) },
				options.map((option) => react.createElement("option", { key: option.value, value: option.value }, option.label)),
			);
		}
		//#endregion

		//#region sections
		/**
		 * Login-page appearance.
		 * @param props - state, patch, busy.
		 */
		function AppearanceCard({ state, patch, busy }) {
			const settings = state.settings;
			return react.createElement(
				"div",
				{ className: "dxg-card" },
				react.createElement(Row, {
					label: "登录页标题",
					hint: "显示在登录卡片顶部与浏览器标签上",
				}, react.createElement(Field, {
					value: settings.pageTitle,
					size: "lg",
					disabled: busy,
					onCommit: (value) => patch({ pageTitle: value }),
				})),
				react.createElement(Row, {
					label: "手机端适配",
					hint: "对手机/平板浏览器注入自适应样式与状态栏修正",
				}, react.createElement(Switch, {
					checked: settings.mobileAdaptation,
					disabled: busy,
					onChange: (value) => patch({ mobileAdaptation: value }),
				})),
				react.createElement(Row, {
					label: "手机端字号",
					hint: "100% 为原样，范围 80–160",
				}, react.createElement(Field, {
					type: "number",
					size: "md",
					min: 80,
					max: 160,
					value: settings.mobileFontScale,
					disabled: busy || !settings.mobileAdaptation,
					onCommit: (value) => value === "" ? undefined : patch({ mobileFontScale: value }),
				})),
			);
		}

		/**
		 * Session lifetime and lockout policy.
		 * @param props - state, patch, busy.
		 */
		function PolicyCard({ state, patch, busy }) {
			const settings = state.settings;
			return react.createElement(
				"div",
				{ className: "dxg-card" },
				react.createElement(Row, {
					label: "登录有效期（天）",
					hint: "滑动续期：这段时间内继续使用就不会掉线",
				}, react.createElement(Field, {
					type: "number",
					min: 1,
					max: 3650,
					value: settings.sessionDays,
					disabled: busy,
					onCommit: (value) => value === "" ? undefined : patch({ sessionDays: value }),
				})),
				react.createElement(Row, {
					label: "提前续期（天）",
					hint: "剩余时间少于这个天数时自动重签 Cookie",
				}, react.createElement(Field, {
					type: "number",
					min: 0,
					max: 3650,
					value: settings.renewBeforeDays,
					disabled: busy,
					onCommit: (value) => value === "" ? undefined : patch({ renewBeforeDays: value }),
				})),
				react.createElement(Row, {
					label: "失败次数上限",
					hint: "同一来源连续输错达到该次数即锁定",
				}, react.createElement(Field, {
					type: "number",
					min: 1,
					max: 100,
					value: settings.maxFailures,
					disabled: busy,
					onCommit: (value) => value === "" ? undefined : patch({ maxFailures: value }),
				})),
				react.createElement(Row, {
					label: "计数窗口（分钟）",
					hint: "超过这个时间没有失败就重新计数",
				}, react.createElement(Field, {
					type: "number",
					min: 1,
					max: 1440,
					value: settings.windowMinutes,
					disabled: busy,
					onCommit: (value) => value === "" ? undefined : patch({ windowMinutes: value }),
				})),
				react.createElement(Row, {
					label: "锁定时长（分钟）",
					hint: "锁定期间即使口令正确也不放行",
				}, react.createElement(Field, {
					type: "number",
					min: 1,
					max: 1440,
					value: settings.lockMinutes,
					disabled: busy,
					onCommit: (value) => value === "" ? undefined : patch({ lockMinutes: value }),
				})),
				react.createElement(Row, {
					label: "Cookie 安全策略",
					hint: "auto 会按当前协议与公网地址自动判断",
				}, react.createElement(Select, {
					value: settings.cookieSecure,
					options: [
						{ value: "auto", label: "auto（推荐）" },
						{ value: "always", label: "始终 Secure" },
						{ value: "never", label: "从不 Secure" },
					],
					onCommit: (value) => patch({ cookieSecure: value }),
				})),
				react.createElement(Row, {
					label: "Cookie 名称",
					hint: "与其它服务冲突时才需要改",
				}, react.createElement(Field, {
					value: settings.cookieName,
					disabled: busy,
					onCommit: (value) => patch({ cookieName: value }),
				})),
				react.createElement(Row, {
					label: "信任反向代理",
					hint: "从 X-Forwarded-For 取真实来源，仅用于限速与审计",
				}, react.createElement(Switch, {
					checked: settings.trustProxy,
					disabled: busy,
					onChange: (value) => patch({ trustProxy: value }),
				})),
			);
		}

		/**
		 * Radios for the instance's public address.
		 * @param props - state, patch, busy.
		 */
		function AddressCard({ state, patch, busy }) {
			const settings = state.settings;
			const runtime = state.runtime ?? {};
			const advertised = typeof runtime.advertised === "string" ? runtime.advertised : "";
			const effective = typeof runtime.effectivePublicUrl === "string" ? runtime.effectivePublicUrl : "";
			const fromSetting = settings.publicUrl.length > 0;
			return react.createElement(
				"div",
				{ className: "dxg-card" },
				react.createElement(Row, {
					label: "公网地址",
					hint: fromSetting
						? "手机/外网访问本实例时使用的地址"
						: effective
							? `当前生效：${effective}（留空即使用宿主的公布地址；这里填了就以这里为准）`
							: "手机/外网访问本实例时使用的地址；留空则用请求自身的来源",
				}, react.createElement(Field, {
					value: settings.publicUrl,
					size: "lg",
					placeholder: advertised || "自动（请求来源）",
					disabled: busy,
					onCommit: (value) => patch({ publicUrl: value }),
				})),
				react.createElement(Row, {
					label: "启动地址",
					hint: "留空则使用宿主通过 --public-url 公布的一次性 token 地址",
				}, react.createElement(Field, {
					value: settings.launchUrl,
					size: "lg",
					placeholder: "自动",
					disabled: busy,
					onCommit: (value) => patch({ launchUrl: value }),
				})),
				react.createElement(Row, {
					label: "免登录放行路径",
					hint: "每行一个，必须以 / 开头；用于健康检查、图标等",
				}, react.createElement("textarea", {
					className: "dxg-input",
					style: { width: 320, minHeight: 64, resize: "vertical", textAlign: "left" },
					defaultValue: (settings.allowPaths ?? []).join("\n"),
					disabled: busy,
					onBlur: (event) => patch({ allowPaths: event.target.value.split("\n") }),
				})),
			);
		}

		/**
		 * Account list plus the create form.
		 * @param props - state, busy, onUser, onRemove.
		 */
		function AccountsCard({ state, busy, onUser, onRemove }) {
			const [name, setName] = useState("");
			const [password, setPassword] = useState("");
			const [confirm, setConfirm] = useState("");
			const users = state.users ?? [];
			const ready = name.trim().length > 0 && password.length >= 6 && password === confirm;
			const submit = () => {
				if (!ready) return;
				onUser(name.trim(), password);
				setPassword("");
				setConfirm("");
			};
			return react.createElement(
				"div",
				{ className: "dxg-card" },
				users.length === 0
					? react.createElement("div", { className: "dxg-note" }, "还没有账号 —— 登录门当前是关闭的，任何人都能直接打开这个实例。创建第一个账号后立即生效。")
					: null,
				react.createElement(
					"div",
					{ className: "dxg-list" },
					users.map((user) => react.createElement(
						"div",
						{ className: "dxg-item", key: user.name },
						react.createElement(
							"div",
							{ className: "dxg-item-main" },
							react.createElement("span", { className: "dxg-item-title" }, user.name),
							react.createElement("span", { className: "dxg-item-sub" }, `创建于 ${when(user.createdAt)} · 最近修改 ${when(user.updatedAt)}`),
						),
						react.createElement("button", {
							type: "button",
							className: "dxg-btn",
							"data-variant": "danger",
							disabled: Boolean(busy),
							onClick: () => onRemove(user.name),
						}, "删除"),
					)),
				),
				react.createElement("div", { className: "dxg-row", style: { borderBottom: 0 } },
					react.createElement("div", { className: "dxg-row-main" },
						react.createElement("span", { className: "dxg-row-label" }, "新增账号 / 重设口令"),
						react.createElement("span", { className: "dxg-row-hint" }, "口令至少 6 位；同名账号会被覆盖，其现有会话一并失效"),
					),
				),
				react.createElement("div", { style: { display: "flex", flexWrap: "wrap", gap: 8, paddingBottom: 14 } },
					react.createElement(Field, { value: name, placeholder: "账号", onCommit: setName }),
					react.createElement("input", {
						className: "dxg-input",
						style: { width: 160 },
						type: "password",
						value: password,
						placeholder: "口令",
						autoComplete: "new-password",
						onChange: (event) => setPassword(event.target.value),
					}),
					react.createElement("input", {
						className: "dxg-input",
						style: { width: 160 },
						type: "password",
						value: confirm,
						placeholder: "再输一次",
						autoComplete: "new-password",
						onChange: (event) => setConfirm(event.target.value),
						onKeyDown: (event) => { if (event.key === "Enter") submit(); },
					}),
					react.createElement("button", {
						type: "button",
						className: "dxg-btn",
						"data-variant": "primary",
						disabled: Boolean(busy) || !ready,
						onClick: submit,
					}, "保存账号"),
				),
			);
		}

		/**
		 * Live sessions, revocable one by one or all at once.
		 * @param props - state, busy, onRevoke, onRevokeAll.
		 */
		function SessionsCard({ state, busy, onRevoke, onRevokeAll }) {
			const sessions = state.sessions ?? [];
			return react.createElement(
				"div",
				{ className: "dxg-card" },
				sessions.length === 0
					? react.createElement("div", { className: "dxg-row" },
						react.createElement("div", { className: "dxg-row-main" },
							react.createElement("span", { className: "dxg-row-label" }, "当前没有已登录的浏览器"),
							react.createElement("span", { className: "dxg-row-hint" }, "登录成功后这里会列出每一台设备的会话"),
						),
					)
					: react.createElement("div", { className: "dxg-list" },
						sessions.map((session) => react.createElement(
							"div",
							{ className: "dxg-item", key: session.id },
							react.createElement(
								"div",
								{ className: "dxg-item-main" },
								react.createElement("span", { className: "dxg-item-title" },
									session.user,
									session.current ? react.createElement("span", { className: "dxg-tag" }, "本机") : null,
								),
								react.createElement("span", { className: "dxg-item-sub" }, `${session.ip || "未知来源"} · 最近 ${when(session.seen)} · 到期 ${when(session.expires)}`),
								react.createElement("span", { className: "dxg-item-sub" }, session.agent || "—"),
							),
							react.createElement("button", {
								type: "button",
								className: "dxg-btn",
								"data-variant": "danger",
								disabled: Boolean(busy),
								onClick: () => onRevoke(session.id),
							}, "踢下线"),
						)),
					),
				sessions.length > 0
					? react.createElement("div", { className: "dxg-actions" },
						react.createElement("button", {
							type: "button",
							className: "dxg-btn",
							"data-variant": "danger",
							disabled: Boolean(busy),
							onClick: onRevokeAll,
						}, "全部踢下线"),
					)
					: null,
			);
		}
		//#endregion

		//#region panel
		/** Tabs, in display order. */
		const TABS = [
			{ id: "access", label: "接入" },
			{ id: "devices", label: "在线会话" },
		];

		/** Which tab the operator last looked at. */
		const TAB_KEY = "dshx-gate-settings-tab";

		/**
		 * The whole「远程设置」panel.
		 *
		 * One state fetch drives every card, and every mutation refetches: the
		 * data is small, and a stale card after a policy change would be worse
		 * than one extra round trip.
		 * @param props - slot props; `close` dismisses the settings panel.
		 */
		function RemoteGateSection({ close }) {
			const [state, setState] = useState(null);
			const [error, setError] = useState("");
			const [flash, setFlash] = useState("");
			const [busy, setBusy] = useState(false);
			// Destructive actions used to call window.confirm, which is a no-op in
			// the desktop shell: wry's UIDelegate implements the file panel, media
			// permission and new-window callbacks but not
			// `runJavaScriptConfirmPanel`, and an unimplemented callback means
			// "cancelled" — so the button looked dead. Ask in the page instead.
			const [pending, setPending] = useState(null);
			const [tab, setTab] = useState(() => {
				try {
					return localStorage.getItem(TAB_KEY) || "access";
				} catch {
					return "access";
				}
			});

			useEffect(() => {
				ensureStyle();
			}, []);

			const reload = useCallback(async () => {
				try {
					const next = await call("state");
					setState(next);
					setError("");
				} catch (cause) {
					setError(String(cause?.message ?? cause));
				}
			}, []);

			useEffect(() => {
				reload();
			}, [reload]);

			useEffect(() => {
				try {
					localStorage.setItem(TAB_KEY, tab);
				} catch {
					/* private mode */
				}
			}, [tab]);

			/**
			 * Ask before a destructive action, in the page rather than a native
			 * dialog the desktop shell cannot show.
			 * @param message - what is about to happen.
			 * @param action - what to run when confirmed.
			 */
			const ask = useCallback((message, action) => {
				setPending({ message, action });
			}, []);

			/**
			 * Run the pending action, then forget it.
			 */
			const confirmPending = useCallback(() => {
				const next = pending;
				setPending(null);
				if (next) next.action();
			}, [pending]);

			/**
			 * Run one mutation, then refresh and report.
			 * @param work - async action returning a short success message.
			 */
			const run = useCallback(async (work) => {
				setBusy(true);
				setError("");
				setFlash("");
				try {
					const message = await work();
					await reload();
					if (message) setFlash(message);
				} catch (cause) {
					setError(String(cause?.message ?? cause));
				} finally {
					setBusy(false);
				}
			}, [reload]);

			const patch = useCallback((body) => {
				run(async () => {
					await call("settings", { method: "POST", body });
					return "已保存";
				});
			}, [run]);

			const setUser = useCallback((name, password) => {
				run(async () => {
					await call("user", { method: "POST", body: { name, password } });
					return `账号 ${name} 已保存`;
				});
			}, [run]);

			const removeUser = useCallback((name) => {
				ask(`删除账号 ${name}？它的全部会话会立刻失效。`, () => run(async () => {
					await call("user", { method: "POST", body: { name, remove: true } });
					return `账号 ${name} 已删除`;
				}));
			}, [run, ask]);

			const revoke = useCallback((id) => {
				run(async () => {
					await call("session", { method: "POST", body: { id } });
					return "已踢下线";
				});
			}, [run]);

			const revokeAll = useCallback(() => {
				ask("让所有已登录的浏览器失效？包括当前这台。", () => run(async () => {
					await call("session", { method: "POST", body: { all: true } });
					return "全部会话已撤销";
				}));
			}, [run, ask]);

			if (!state) {
				return react.createElement(
					"div",
					{ className: "dxg" },
					react.createElement("h2", { className: "dxg-title" }, "远程设置"),
					error
						? react.createElement("div", { className: "dxg-error" }, error)
						: react.createElement("div", { className: "dxg-card" },
							react.createElement("div", { className: "dxg-row" },
								react.createElement("div", { className: "dxg-row-main" },
									react.createElement("span", { className: "dxg-row-label" }, "正在读取配置…"),
								),
							),
						),
				);
			}

			const runtime = state.runtime ?? {};
			const notArmed = runtime.on === false;

			return react.createElement(
				"div",
				{ className: "dxg" },
				react.createElement("h2", { className: "dxg-title" }, "远程设置"),
				react.createElement("div", { className: "dxg-group" },
					react.createElement("h3", null, "登录门"),
					react.createElement("div", { className: "dxg-card" },
						react.createElement("div", { className: "dxg-row" },
							react.createElement("div", { className: "dxg-row-main" },
								react.createElement("span", { className: "dxg-row-label" },
									"状态",
									react.createElement("span", { className: "dxg-badge", "data-on": runtime.on ? "true" : "false", style: { marginLeft: 8 } },
										runtime.on ? "已启用" : "未启用（无账号）"),
								),
								react.createElement("span", { className: "dxg-row-hint" },
									`${runtime.users ?? 0} 个账号 · ${runtime.sessions ?? 0} 个在线会话 · 状态目录 ${state.dir}`),
							),
						),
						react.createElement("div", { className: "dxg-row" },
							react.createElement("div", { className: "dxg-row-main" },
								react.createElement("span", { className: "dxg-row-label" }, "启动地址（自动发现）"),
								react.createElement("span", { className: "dxg-mono" }, runtime.launch || "宿主尚未公布带 token 的地址"),
							),
						),
					),
				),

				notArmed
					? react.createElement("div", { className: "dxg-note" }, "还没有账号，登录门是关闭的。在下方「账号」里创建第一个账号即可启用，无需重启。")
					: null,
				error ? react.createElement("div", { className: "dxg-error" }, error) : null,
				flash ? react.createElement("div", { className: "dxg-ok" }, flash) : null,
				pending
					? react.createElement("div", { className: "dxg-confirm" },
						react.createElement("span", { style: { flex: 1 } }, pending.message),
						react.createElement("button", {
							type: "button",
							className: "dxg-btn",
							disabled: busy,
							onClick: () => setPending(null),
						}, "取消"),
						react.createElement("button", {
							type: "button",
							className: "dxg-btn",
							"data-variant": "danger",
							disabled: busy,
							onClick: confirmPending,
						}, "确认"),
					)
					: null,

				react.createElement("div", { style: { display: "flex", gap: 6, marginBottom: -12 } },
					TABS.map((item) => react.createElement("button", {
						key: item.id,
						type: "button",
						className: "dxg-btn",
						"data-variant": tab === item.id ? "primary" : undefined,
						onClick: () => setTab(item.id),
					}, item.label)),
				),

				tab === "access"
					? react.createElement(react.Fragment, null,
						react.createElement("div", { className: "dxg-group" },
							react.createElement("h3", null, "账号"),
							react.createElement(AccountsCard, { state, busy, onUser: setUser, onRemove: removeUser }),
						),
						react.createElement("div", { className: "dxg-group" },
							react.createElement("h3", null, "登录页外观"),
							react.createElement(AppearanceCard, { state, patch, busy }),
						),
						react.createElement("div", { className: "dxg-group" },
							react.createElement("h3", null, "会话与防护"),
							react.createElement(PolicyCard, { state, patch, busy }),
						),
						react.createElement("div", { className: "dxg-group" },
							react.createElement("h3", null, "地址与放行"),
							react.createElement(AddressCard, { state, patch, busy }),
						),
					)
					: react.createElement("div", { className: "dxg-group" },
						react.createElement("h3", null, "在线会话"),
						react.createElement(SessionsCard, { state, busy, onRevoke: revoke, onRevokeAll: revokeAll }),
					),
			);
		}
		//#endregion

		//#region plugin body
		/** Services required by the client plugin. */
		const inject = ["slots"];

		/**
		 * Client plugin body: register the「远程设置」section in Settings.
		 * @param ctx - client root context.
		 */
		function apply(ctx) {
			ensureStyle();
			ctx.slots.inject("settings.section", () => ctx.slots.register({
				name: "settings.section",
				id: "auth-gate",
				order: 26,
				label: () => "远程设置"
			}, RemoteGateSection));
		}
		//#endregion

		exports.RemoteGateSection = RemoteGateSection;
		exports.apply = apply;
		exports.inject = inject;
		return module.exports;
	}
});
