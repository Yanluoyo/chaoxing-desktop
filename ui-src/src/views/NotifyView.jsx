import React from 'react';
import { Send } from 'lucide-react';
import { Group, FieldRow, TextInput, SelectInput } from '../components.jsx';

export default function NotifyView({ config, setNotify, onTestNotify, testing }) {
  const n = config.notification;
  const provider = n.provider || 'ServerChan';
  return (
    <div className="page-content" style={{ maxWidth: 680 }}>
      <div className="settings-grid" style={{ gridTemplateColumns: '1fr' }}>
        <Group label="外部推送通知（全部任务完成或出错时自动推送）">
          <FieldRow label="推送服务 provider">
            <SelectInput
              value={provider}
              onChange={(v) => setNotify('provider', v)}
              options={[
                { value: 'ServerChan', label: 'ServerChan（Server 酱）' },
                { value: 'Qmsg', label: 'Qmsg（Qmsg 酱）' },
                { value: 'Bark', label: 'Bark（iOS）' },
                { value: 'Telegram', label: 'Telegram Bot' },
              ]}
              width={240}
            />
          </FieldRow>
          <FieldRow
            label="推送 URL（包含 Key，留空则不启用通知）"
            stack
          >
            <TextInput value={n.url} onChange={(v) => setNotify('url', v)} placeholder="https://sctapi.ftqq.com/你的Key.send" mono width="100%" />
          </FieldRow>
          <FieldRow label="Telegram chat_id（仅 Telegram 服务需要）">
            <TextInput value={n.tg_chat_id} onChange={(v) => setNotify('tg_chat_id', v)} width={230} />
          </FieldRow>
          <div className="group-row">
            <div className="row-text">
              <div className="row-label">发送测试消息</div>
              <div className="row-desc">向当前配置的推送地址发送一条测试通知，验证 Key 是否有效</div>
            </div>
            <button className="btn" onClick={onTestNotify} disabled={testing}>
              <Send size={13} strokeWidth={1.8} />
              {testing ? '发送中…' : '发送测试通知'}
            </button>
          </div>
        </Group>
      </div>
    </div>
  );
}
