// What the user sees when a part of the window could not be drawn. Without it React takes
// the whole window away, and there is nothing left to click.

import { TriangleAlert } from 'lucide-react';
import { Component, type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './ui/button';
import { EmptyState } from './ui/empty-state';
import { WindowStrip } from './window-strip';

function Failed({
  onRetry,
  isWholeWindow,
}: {
  readonly onRetry: () => void;
  readonly isWholeWindow: boolean;
}): ReactElement {
  const t = useTranslations('chrome');
  const said = (
    <EmptyState
      role="alert"
      testId="render-failed"
      icon={<TriangleAlert size={28} aria-hidden="true" className="text-warning-text" />}
      title={t('renderFailedTitle')}
      body={t('renderFailedBody')}
      action={
        <Button variant="outline" onClick={onRetry} data-testid="render-retry" className="mt-2">
          {t('renderFailedRetry')}
        </Button>
      }
    />
  );
  if (!isWholeWindow) return said;
  return (
    <main className="flex h-screen flex-col bg-background text-foreground">
      <WindowStrip />
      {said}
    </main>
  );
}

interface RenderGuardProps {
  readonly children: ReactNode;
  // It is the whole window, which is loaded anew when it failed. A part is drawn again.
  readonly isWholeWindow?: boolean;
}

export class RenderGuard extends Component<RenderGuardProps, { readonly isFailed: boolean }> {
  override state = { isFailed: false };

  static getDerivedStateFromError(): { isFailed: boolean } {
    return { isFailed: true };
  }

  private readonly retry = (): void => {
    if (this.props.isWholeWindow === true) window.location.reload();
    else this.setState({ isFailed: false });
  };

  override render(): ReactNode {
    const { children, isWholeWindow = false } = this.props;
    if (!this.state.isFailed) return children;
    return <Failed onRetry={this.retry} isWholeWindow={isWholeWindow} />;
  }
}
