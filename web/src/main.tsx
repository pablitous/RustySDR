import { StrictMode, Suspense, lazy } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { Settings } from './settings/Settings';
import './styles.css';
import './theme';

// El mapa (Leaflet) se carga solo al abrirlo.
const MapPage = lazy(() => import('./map/MapPage').then((m) => ({ default: m.MapPage })));

const RecordingsPage = lazy(() => import('./pages/RecordingsPage').then((m) => ({ default: m.RecordingsPage })));

function Root() {
  const path = location.pathname;
  if (path.startsWith('/settings')) return <Settings />;
  if (path.startsWith('/map'))
    return (
      <Suspense fallback={null}>
        <MapPage />
      </Suspense>
    );
  if (path.startsWith('/recordings'))
    return (
      <Suspense fallback={null}>
        <RecordingsPage />
      </Suspense>
    );
  return <App />;
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <Root />
  </StrictMode>,
);
