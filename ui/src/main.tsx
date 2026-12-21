import { MutationCache, QueryCache, QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { createRootRoute, createRoute, createRouter, lazyRouteComponent, Outlet, RouterProvider, redirect } from '@tanstack/react-router';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
// Fonts, colour tokens and base styles shared with namarr (github.com/firsttris/design), before haul's own
import '@firsttris/design/fonts.css';
import '@firsttris/design/tokens.css';
import '@firsttris/design/base.css';
import './styles.css';
import { ApiError, type AuthState, api, post } from './api';
import { Layout } from './components/Layout';
import { useLang } from './i18n';
import './theme';
import { useLiveEvents } from './live';
import * as m from './paraglide/messages';
import { Login } from './routes/Login';

const onAuthError = (err: unknown) => {
  if (err instanceof ApiError && err.status === 401) queryClient.invalidateQueries({ queryKey: ['auth'] });
};

/**
 * Desktop mode: the window opens with `#desktop=<token>` and logs in with it. Taken out of the
 * address before the router reads it, so it is neither shown nor kept in the history.
 */
function takeDesktopToken() {
  const token = /^#desktop=([0-9a-f]+)$/.exec(location.hash)?.[1];
  if (token) history.replaceState(history.state, '', location.pathname + location.search);
  return token;
}
const desktopToken = takeDesktopToken();

const queryClient = new QueryClient({
  queryCache: new QueryCache({ onError: onAuthError }),
  mutationCache: new MutationCache({ onError: onAuthError }),
  defaultOptions: { queries: { staleTime: 5_000, retry: (n, err) => !(err instanceof ApiError && err.status === 401) && n < 2 } },
});

function Root() {
  const auth = useQuery({ queryKey: ['auth'], queryFn: () => api<AuthState>('/auth/state'), staleTime: Infinity });
  const loggedIn = !!auth.data?.loggedIn;
  // Remounting on a language change re-renders every text, also those only formatted (numbers, dates).
  const lang = useLang();
  useLiveEvents(loggedIn);
  if (auth.isPending)
    return (
      <div className="login" role="status">
        <span className="subtitle">{m.common_loading()}</span>
      </div>
    );
  if (auth.isError)
    return (
      <div className="login">
        <div className="notice">{m.app_serverUnreachable({ error: auth.error.message })}</div>
      </div>
    );
  if (!loggedIn) return <Login setup={!!auth.data?.setupRequired} desktop={!!auth.data?.desktop} />;
  return (
    <Layout key={lang}>
      <Outlet />
    </Layout>
  );
}

// Each page is its own chunk (the table code only comes with the pages that use it); the router
// loads it before it renders the route.
const DownloadsPage = lazyRouteComponent(() => import('./routes/Downloads'), 'DownloadsPage');
const CollectorPage = lazyRouteComponent(() => import('./routes/Collector'), 'CollectorPage');
const AccountsPage = lazyRouteComponent(() => import('./routes/Accounts'), 'AccountsPage');
const SettingsPage = lazyRouteComponent(() => import('./routes/Settings'), 'SettingsPage');
const DonePage = lazyRouteComponent(() => import('./routes/Done'), 'DonePage');

const rootRoute = createRootRoute({ component: Root });
const routeTree = rootRoute.addChildren([
  createRoute({ getParentRoute: () => rootRoute, path: '/', component: DownloadsPage }),
  createRoute({ getParentRoute: () => rootRoute, path: '/linksammler', component: CollectorPage }),
  createRoute({
    getParentRoute: () => rootRoute,
    path: '/fertig',
    component: DonePage,
    validateSearch: (s: Record<string, unknown>) => ({ path: typeof s.path === 'string' ? s.path : '' }),
  }),
  createRoute({ getParentRoute: () => rootRoute, path: '/accounts', component: AccountsPage }),
  createRoute({
    getParentRoute: () => rootRoute,
    path: '/einstellungen',
    beforeLoad: () => {
      throw redirect({ to: '/einstellungen/$bereich', params: { bereich: 'downloads' }, replace: true });
    },
  }),
  createRoute({ getParentRoute: () => rootRoute, path: '/einstellungen/$bereich', component: SettingsPage }),
]);
const router = createRouter({ routeTree });

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}

// A wrong token (an old window) ends on the login page, which says where to open Haul.
const desktopLogin = desktopToken ? post('/auth/desktop', { token: desktopToken }).catch(() => {}) : Promise.resolve();
desktopLogin.then(() =>
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={router} />
      </QueryClientProvider>
    </StrictMode>,
  ),
);
