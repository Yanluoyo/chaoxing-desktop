import React from 'react';
import { createRoot } from 'react-dom/client';
import App from './App.jsx';
import 'number-flow';

class ErrorBoundary extends React.Component {
  constructor(props) {
    super(props);
    this.state = { error: null };
  }
  static getDerivedStateFromError(error) {
    return { error };
  }
  componentDidCatch(error, info) {
    console.error('UI render error:', error, info);
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div style={{ display: 'grid', placeItems: 'center', height: '100%', padding: 24 }}>
        <div className="group-card" style={{ maxWidth: 460, padding: 24 }}>
          <h2 className="page-title" style={{ fontSize: 17 }}>界面渲染遇到异常</h2>
          <p className="page-subtitle" style={{ marginTop: 8, wordBreak: 'break-all' }}>
            {String(this.state.error?.message || this.state.error)}
          </p>
          <button
            className="btn btn-primary"
            style={{ marginTop: 16 }}
            onClick={() => {
              this.setState({ error: null });
              window.location.reload();
            }}
          >
            重新加载界面
          </button>
        </div>
      </div>
    );
  }
}

createRoot(document.getElementById('root')).render(
  <ErrorBoundary>
    <App />
  </ErrorBoundary>,
);
