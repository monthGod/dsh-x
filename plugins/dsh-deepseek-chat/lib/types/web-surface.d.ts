import type { PropsRuntime } from '@deepseek-ai/dsh-client-ui-slots';
import type { DesktopBrowserBridge, DesktopBrowserReservation } from '@deepseek-ai/dsh-client-ui-sidebar-browser/types';
import { type DshChatBridgeProps } from './ui.js';
/**
 * 宿主无关的文档生命周期语义。DSH X 壳直接给出这些（onDocumentEvent）；
 * Electron 桌面壳给的是 <webview> 的 did-* DOM 事件，由下方映射表归一。
 * 插件只依赖这里的语义，不依赖任何一种宿主的时序细节。
 */
export interface DshxDocumentEvent {
    readonly type: 'document-start' | 'dom-ready' | 'load' | 'load-start' | 'load-stop' | 'navigation' | 'in-page-navigation' | 'title' | 'load-failed' | 'crashed';
    readonly url: string;
    readonly title: string;
    readonly isMainFrame: boolean;
    readonly canGoBack: boolean;
    readonly canGoForward: boolean;
    readonly loading: boolean;
    readonly errorCode?: number;
    readonly errorDescription?: string;
    readonly message?: string;
}
/** 语义事件能力是 DSH X 壳的可选扩展；Electron 桌面壳没有，插件按可用性退化。 */
export interface DshxDocumentBridge extends DesktopBrowserBridge {
    onDocumentEvent?(lease: DesktopBrowserReservation['lease'], listener: (event: DshxDocumentEvent) => void): () => void;
}
/** Read only the product's documented origin-scoped Browser capability. */
export declare function getDesktopBrowserBridge(): DshxDocumentBridge | undefined;
/** Stable overlay owner: layout changes reuse the guest; leaving CHAT releases it for DevTools. */
export declare function DshChatWebSurface({ bridge, nativeBrowser }: PropsRuntime<'shell.overlay'> & DshChatBridgeProps & {
    readonly nativeBrowser?: DshxDocumentBridge;
}): import("react").ReactPortal;
