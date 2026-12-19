import { onTokenChange, token } from '$lib/api';

/** Reactive login state. localStorage is not reactive, so components read this instead of token(). */
export const auth = $state({ loggedIn: token() !== null });

onTokenChange(() => {
	auth.loggedIn = token() !== null;
});
