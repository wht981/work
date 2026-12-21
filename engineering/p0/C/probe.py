"""P0-C fixed read-only experiment. No account, path or thread arguments."""
TARGET = '00000000-0000-4000-8000-000000000008'
READ = {'threadId': TARGET}
TURNS = {**READ, 'limit': 1, 'itemsView': 'notLoaded'}
ITEMS = {**READ, 'turnId': 'turn-C', 'limit': 1}
PARAMS = {
    'initialize': {'clientInfo': {'name': 'work_probe', 'version': '1.0'}},
    'initialized': None,
    'thread/loaded/list': {'limit': 1},
    'thread/list': {'limit': 1},
    'thread/read': READ,
    'thread/turns/list': TURNS,
    'thread/items/list': ITEMS,
}


class Stop(Exception):
    """Unknown result. No fallback RPC or response to server requests."""


def require(condition):
    if not condition:
        raise Stop()


def validate(msg):
    method = msg.get('method')
    require(method in PARAMS)
    if method == 'initialized':
        require(msg == {'method': 'initialized'})
    else:
        require(set(msg) == {'method', 'params', 'id'} and type(msg['id']) is int)
        require(msg['params'] == PARAMS[method])


def request(exchange, number, method, expected_error=None):
    msg = {'method': method, 'id': number, 'params': PARAMS[method].copy()}
    validate(msg)
    reply = exchange(msg)
    require(isinstance(reply, dict) and 'method' not in reply)
    require(type(reply.get('id')) is int and reply['id'] == number)
    if expected_error is not None:
        error = reply.get('error', {})
        require('result' not in reply and isinstance(error, dict))
        require((error.get('code'), error.get('message')) == expected_error)
        return None
    require('error' not in reply and isinstance(reply.get('result'), dict))
    return reply['result']


def handshake(exchange, home=None):
    info = request(exchange, 1, 'initialize')
    require(bool(info.get('userAgent')))
    if home is not None:
        require(info.get('codexHome') == str(home))
    msg = {'method': 'initialized'}
    validate(msg)
    exchange(msg)


def observe(exchange, allowed, turn):
    """Synthetic success path. Read at most one page, never follow arbitrary IDs."""
    require(allowed is True and turn == ITEMS['turnId'])
    handshake(exchange)
    thread = request(exchange, 2, 'thread/read')['thread']
    require(thread['id'] == TARGET)
    page = request(exchange, 3, 'thread/turns/list')['data']
    require(len(page) == 1 and page[0]['id'] == turn)
    require(page[0]['status'] == 'completed')
    items = request(exchange, 4, 'thread/items/list')['data']
    require(len(items) == 1 and items[0]['turnId'] == turn)
    return page[0]['status']
