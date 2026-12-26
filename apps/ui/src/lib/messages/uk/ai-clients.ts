// AI clients: My AI clients (Manage) and the organization's AI clients page.
export const messages: Readonly<Record<string, string>> = {
  "My AI clients": "Мої клієнти ШІ",
  "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you. Choose what each may do and in which organizations.":
    "Застосунки на кшталт Claude, ChatGPT і Cursor, яким ви дозволили використовувати Everruns MCP від вашого імені. Виберіть, що кожен може робити і в яких організаціях.",
  "Changes apply within a minute. Narrowing never needs a new approval.":
    "Зміни набувають чинності протягом хвилини. Звуження доступу ніколи не потребує нового схвалення.",
  "All my organizations": "Усі мої організації",
  "The client could not be updated:": "Не вдалося оновити клієнт:",
  "Read and change data, run agents, send messages.":
    "Читати й змінювати дані, запускати агентів, надсилати повідомлення.",
  "Read agents, sessions, files and history.": "Читати агентів, сеанси, файли й історію.",
  "{count} organizations": "Організацій: {count}",
  "Blocked in {org}": "Заблоковано в {org}",
  "External AI clients (Claude, ChatGPT, Cursor, ...) that members of {org} approved to act as them here, and which clients this organization accepts.":
    "Зовнішні клієнти ШІ (Claude, ChatGPT, Cursor, ...), яким учасники {org} дозволили діяти від свого імені тут, і які клієнти приймає ця організація.",
  "Which clients may act in this organization": "Які клієнти можуть діяти в цій організації",
  "Applies to every member. A client that is not allowed stops working here within a minute; it keeps working in the member's other organizations.":
    "Діє для всіх учасників. Недозволений клієнт перестає працювати тут протягом хвилини; в інших організаціях учасника він працює далі.",
  "The policy could not be saved:": "Не вдалося зберегти політику:",
  "No AI clients act in this organization": "У цій організації не діє жоден клієнт ШІ",
  "When a member approves an AI client to use Everruns MCP here, it appears in this list.":
    "Коли учасник схвалить клієнт ШІ для Everruns MCP тут, він з’явиться в цьому списку.",
  "Status here": "Стан тут",
  "Self-registered, redirects to": "Самозареєстрований, перенаправляє на",
  Nobody: "Ніхто",
  Unblock: "Розблокувати",
  Block: "Заблокувати",
  "Changes are recorded in the audit log. Members can still revoke their own clients in Settings > My AI clients.":
    "Зміни записуються в журнал аудиту. Учасники й далі можуть відкликати власні клієнти в Налаштування > Мої клієнти ШІ.",
  "Verified by {host}.": "Перевірено {host}.",
  "Self-registered.": "Самозареєстрований.",
  "Redirects to {hosts}.": "Перенаправляє на {hosts}.",
  "Organization rule": "Правило організації",
  "People using it here": "Хто використовує тут",
  "Remove cuts that person's client off in this organization only. It does not touch their other organizations.":
    "Вилучення відрізає клієнт цієї людини лише в цій організації. Її інші організації це не зачіпає.",
  "The change could not be saved:": "Не вдалося зберегти зміну:",
  "Any client": "Будь-який клієнт",
  "Members decide. Blocked clients below are still refused.":
    "Вирішують учасники. Заблоковані нижче клієнти все одно відхиляються.",
  "Verified clients only": "Лише перевірені клієнти",
  "Only clients identified by a metadata document (Claude, ChatGPT, Cursor). Self-registered ones are refused.":
    "Лише клієнти, визначені документом метаданих (Claude, ChatGPT, Cursor). Самозареєстровані відхиляються.",
  "Approved clients only": "Лише схвалені клієнти",
  "Only clients an admin marked Allowed below.":
    "Лише клієнти, які адміністратор позначив як дозволені нижче.",
  "Members may use it here, whatever the policy.":
    "Учасники можуть використовувати його тут за будь-якої політики.",
  "Follow the policy": "Діяти за політикою",
  "Refused for every member here.": "Відхиляється для всіх учасників тут.",
  "Allowed by policy": "Дозволено політикою",
  "Refused: not verified": "Відхилено: не перевірений",
  "Refused: not approved": "Відхилено: не схвалений",
  "Only organization admins can manage AI clients.":
    "Керувати клієнтами ШІ можуть лише адміністратори організації.",
  "See the AI apps members use here and choose which ones may act":
    "Переглядайте застосунки ШІ, якими користуються учасники, і вибирайте, яким можна діяти",
  "Enterprise sign-in": "Корпоративний вхід",
  "Let members connect AI clients through your company identity provider (Okta, Entra ID, ...), without a consent screen. The provider issues an identity assertion (ID-JAG) and the client exchanges it here for access to this organization only. The client policy above still applies.":
    "Дозвольте учасникам підключати клієнти ШІ через корпоративного постачальника ідентичності (Okta, Entra ID, ...) без екрана згоди. Постачальник видає твердження ідентичності (ID-JAG), а клієнт обмінює його тут на доступ лише до цієї організації. Політика клієнтів вище все одно діє.",
  "Add identity provider": "Додати постачальника ідентичності",
  "Identity providers could not be loaded:": "Не вдалося завантажити постачальників ідентичності:",
  "Identity provider": "Постачальник ідентичності",
  Tenant: "Тенант",
  "Most access it can give": "Найбільший доступ, який він може надати",
  "People linked": "Пов’язано людей",
  "No identity provider is trusted.": "Жоден постачальник ідентичності не довірений.",
  "A person is matched by the provider's subject id once linked, otherwise by email among this organization's members. Nobody new joins the organization this way. Removing a provider ends its connections.":
    "Людину зіставляють за ідентифікатором суб’єкта в постачальника після зв’язування, інакше за email серед учасників цієї організації. Так ніхто нový не приєднується до організації. Видалення постачальника завершує його підключення.",
  "The provider could not be removed:": "Не вдалося видалити постачальника:",
  "Members signed in to this provider can connect AI clients to {org}.":
    "Учасники, які увійшли до цього постачальника, можуть підключати клієнти ШІ до {org}.",
  "Issuer URL": "URL видавця",
  "Tenant (optional)": "Тенант (необов’язково)",
  "Only when the provider sends a tenant claim":
    "Лише якщо постачальник надсилає твердження tenant",
  "Keys URL (optional)": "URL ключів (необов’язково)",
  "Found from the issuer's OpenID configuration when empty":
    "Визначається з конфігурації OpenID видавця, якщо порожньо",
  "A client can still ask for less with scope mcp:read.":
    "Клієнт усе одно може попросити менше через scope mcp:read.",
  "Read-only tools and commands, whatever the client asks for.":
    "Інструменти й команди лише для читання, хоч би що просив клієнт.",
  "The provider could not be added:": "Не вдалося додати постачальника:",
  "via {provider}": "через {provider}",
  "Managed by {provider}": "Керує {provider}",
  "Your organization's identity provider manages this connection. It comes back when the provider signs you in again; to stop it for good, ask an admin of that organization.":
    "Цим підключенням керує постачальник ідентичності вашої організації. Воно повертається, коли постачальник знову вас авторизує; щоб зупинити його назавжди, зверніться до адміністратора цієї організації.",
};
