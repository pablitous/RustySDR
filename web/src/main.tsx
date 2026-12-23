import { StrictMode, Suspense, lazy } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import './ask';
import './styles.css';
import './theme';

// El mapa (Leaflet) se carga solo al abrirlo.
const MapPage = lazy(() => import('./map/MapPage').then((m) => ({ default: m.MapPage })));

const Settings = lazy(() => import('./settings/Settings').then((m) => ({ default: m.Settings })));
const RecordingsPage = lazy(() => import('./pages/RecordingsPage').then((m) => ({ default: m.RecordingsPage })));
const SatellitesPage = lazy(() => import('./pages/SatellitesPage').then((m) => ({ default: m.SatellitesPage })));
const StatisticsPage = lazy(() => import('./pages/StatisticsPage').then((m) => ({ default: m.StatisticsPage })));

/** Cada página se descarga recién al abrirla. */
const PAGES = {
  settings: Settings,
  map: MapPage,
  recordings: RecordingsPage,
  satellites: SatellitesPage,
  statistics: StatisticsPage,
};

function Root() {
  const Page = PAGES[location.pathname.split('/')[1] as keyof typeof PAGES];
  if (!Page) return <App />;
  return (
    <Suspense fallback={null}>
      <Page />
    </Suspense>
  );
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <Root />
  </StrictMode>,
);
