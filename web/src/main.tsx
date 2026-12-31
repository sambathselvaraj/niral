import "./styles.css";
import { LinkProvider } from "@astryxdesign/core/Link";
import { Theme } from "@astryxdesign/core/theme";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { lazy, StrictMode, Suspense } from "react";
import { createRoot } from "react-dom/client";
import { createBrowserRouter, Link, Outlet, RouterProvider, useRouteError } from "react-router";
import { ApiError, errorText, setSignedOutHandler } from "./api";
import { AiSettings } from "./pages/AiSettings";
import { AiTools } from "./pages/AiTools";
import { ApiKeys } from "./pages/ApiKeys";
import { Authorize } from "./pages/Authorize";
import { Connections } from "./pages/Connections";
import { Groups } from "./pages/Groups";
import { Layout } from "./pages/Layout";
import { SessionEnded } from "./pages/SessionEnded";
import { Library } from "./pages/Library";
import { MailSettings } from "./pages/MailSettings";
import { People } from "./pages/People";
import { Runs } from "./pages/Runs";
import { Schedules } from "./pages/Schedules";
import { SignIn } from "./pages/SignIn";
import { SignInSettings } from "./pages/SignInSettings";
import { endSession, useMe, useUnsaved } from "./session";
import { reporterTheme } from "./theme/built/reporter";
import { Announcements, AppLink, Empty, ErrorNote, LoadingPage } from "./ui";

// These bring the code editor and the PDF viewer, which the other pages do without.
const DesignerPage = lazy(() => import("./designer/DesignerPage").then((m) => ({ default: m.DesignerPage })));
// The guides are long, and few people read them on every visit.
const Help = lazy(() => import("./pages/Help").then((m) => ({ default: m.Help })));
const SetupHelp = lazy(() => import("./pages/Help").then((m) => ({ default: m.SetupHelp })));
const ReportPage = lazy(() => import("./pages/ReportPage").then((m) => ({ default: m.ReportPage })));

const queries = new QueryClient({
  defaultOptions: {
    queries: {
      // Trying again only helps when the server was unreachable or in trouble.
      retry: (count, error) => count < 2 && (!(error instanceof ApiError) || error.status === 0 || error.status >= 500),
      staleTime: 10_000,
    },
  },
});
setSignedOutHandler(() => endSession(queries));

/** Shows the sign-in page in place of whatever was asked for, which then appears after it. */
function Gate() {
  const me = useMe();
  const ended = useUnsaved((s) => s.sessionEnded);
  if (me.isPending) return <LoadingPage />;
  if (me.error) {
    return (
      <main className="page">
        <ErrorNote error={me.error} />
      </main>
    );
  }
  if (!me.data) return <SignIn />;
  return (
    <Suspense fallback={<LoadingPage />}>
      <Outlet />
      {ended && <SessionEnded />}
    </Suspense>
  );
}

function Failed() {
  const error = useRouteError();
  return (
    <main className="page">
      <Empty title="Something went wrong">
        <ErrorNote error={new Error(errorText(error))} />
        <a href="/">Start again</a>
      </Empty>
    </main>
  );
}

function NotFound() {
  return (
    <div className="page">
      <Empty title="There is nothing at this address">
        <Link to="/">Go to the reports</Link>
      </Empty>
    </div>
  );
}

const router = createBrowserRouter([
  {
    element: <Gate />,
    errorElement: <Failed />,
    children: [
      { path: "/design/:id", element: <DesignerPage /> },
      { path: "/oauth/authorize", element: <Authorize /> },
      {
        element: <Layout />,
        children: [
          { path: "/", element: <Library /> },
          { path: "/folders/:id", element: <Library /> },
          { path: "/reports/:id", element: <ReportPage /> },
          { path: "/runs", element: <Runs /> },
          { path: "/help", element: <Help /> },
          { path: "/ai-tools", element: <AiTools /> },
          { path: "/api-keys", element: <ApiKeys /> },
          { path: "/schedules", element: <Schedules /> },
          { path: "/admin/connections", element: <Connections /> },
          { path: "/admin/users", element: <People /> },
          { path: "/admin/groups", element: <Groups /> },
          { path: "/admin/sign-in", element: <SignInSettings /> },
          { path: "/admin/email", element: <MailSettings /> },
          { path: "/admin/ai", element: <AiSettings /> },
          { path: "/admin/setup", element: <SetupHelp /> },
          { path: "*", element: <NotFound /> },
        ],
      },
    ],
  },
]);

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <QueryClientProvider client={queries}>
        <Theme theme={reporterTheme}>
          <LinkProvider component={AppLink}>
            <RouterProvider router={router} />
          </LinkProvider>
          <Announcements />
        </Theme>
      </QueryClientProvider>
    </StrictMode>,
  );
}
